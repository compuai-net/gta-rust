//! Read the opcode-test ROM's self-checking verdict straight from EWRAM.
//!
//! The ROM stores its verdict in STATE (0x02000300):
//!   +0x00  num_cases (u32)
//!   +0x08  cases_run (u32)
//!   +0x0C  last group idx (scratch)
//!   +0x14  fail_count (u32)
//!   +0x30  group status bytes[16]  (0=none,1=ok,2=fail)
//!   +0x100 per-case status bytes[64] (0=pass,1=fail,else=not-run)
//!
//! Usage: gba-core opcode_verdict <rom.gba> [frames]

use gba_core::driver::{self, Config};

fn main() {
    let child = std::thread::Builder::new().stack_size(256 * 1024 * 1024).spawn(real_main).expect("spawn");
    match child.join() { Ok(())=>{}, Err(_)=>std::process::exit(101) }
}

fn real_main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rom = args.get(0).cloned().unwrap_or_default();
    let frames: u32 = args
        .get(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(240);

    let mut cfg = Config::default();
    cfg.rom_path = rom.clone();
    cfg.frames = frames;
    let mut res = driver::Result::default();
    let rc = driver::gba_run(&cfg, &mut res);
    eprintln!("[opcode_verdict] gba_run rc={rc} frames={} cycles={}", res.frames, res.cycles);

    // The driver's run loop is gone; to read STATE we need a Machine. Re-run a
    // minimal machine here so we can poke the bus after the run.
    let mut m = gba_core::machine::Machine::new();
    let sav = gba_core::machine::SavOpts {
        path: String::new(),
        force_type: String::new(),
        force_size: 0,
    };
    if !m.boot(&rom, &sav) {
        eprintln!("[opcode_verdict] boot failed");
        return;
    }
    m.run_to_cycle(frames as u64 * 280_896, 0);

    const STATE: u32 = 0x0200_0300;
    let num = m.bus.read32(STATE + 0x00, 0, false);
    let run = m.bus.read32(STATE + 0x08, 0, false);
    let fail = m.bus.read32(STATE + 0x14, 0, false);
    let mut group = [0u8; 16];
    for i in 0..16 {
        group[i] = m.bus.read8(STATE + 0x30 + i as u32, 0, false);
    }
    let mut cases = [0xFFu8; 96];
    for i in 0..96 {
        cases[i] = m.bus.read8(STATE + 0x100 + i as u32, 0, false);
    }

    println!("num_cases={num} cases_run={run} fail_count={fail}");
    let names = [
        "ARM-LOGIC","ARM-ARITH","ARM-SHIFT","ARM-MUL","ARM-MEM","ARM-BR",
        "ARM-SYS","TH-DP","TH-MEM","TH-BR","TH-SYS",
    ];
    for (i, n) in names.iter().enumerate() {
        let s = match group[i] {
            1 => "OK",
            2 => "FAIL",
            _ => "--",
        };
        println!("  group[{i}] {n}: {s}");
    }
    let n = std::cmp::min(num as usize, 96);
    let mut passed = 0;
    let mut failed = 0;
    let mut norun = 0;
    for i in 0..n {
        match cases[i] {
            0 => passed += 1,
            1 => {
                failed += 1;
                println!("  CASE[{i}] FAIL");
            }
            _ => norun += 1,
        }
    }
    println!("per-case: passed={passed} failed={failed} not_run={norun}");
}




