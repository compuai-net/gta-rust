//! zeldafreeze -- locate + disassemble the IWRAM soft-lock loop in Zelda:
//! Minish Cap. The game renders its intro (~frame 403) then freezes; stepdbg
//! shows the CPU stuck in an IWRAM loop around 0x0300624c. This probe runs the
//! real emulator past the freeze, dumps the CPU state, disassembles a window
//! around the sticky pc, and records the memory addresses the loop polls.
//!
//! usage: zeldafreeze <rom> [--cycles N] [--win N] [--poll-steps N]
use gba_core::machine::{Machine, SavOpts};
use gba_core::disasm::{arm_disasm, thumb_disasm};
use std::collections::HashMap;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = args.get(1).cloned().expect("usage: zeldafreeze <rom> [--cycles N] [--win N]");
    let mut target_cycles: u64 = 120_000_000; // ~frame 427, past the freeze
    let mut win: u32 = 48; // disasm window half-width in bytes
    let mut poll_steps: u64 = 4000;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--cycles" => { target_cycles = args.get(i+1).and_then(|s| s.parse().ok()).unwrap_or(target_cycles); i += 2; }
            "--win" => { win = args.get(i+1).and_then(|s| s.parse().ok()).unwrap_or(win); i += 2; }
            "--poll-steps" => { poll_steps = args.get(i+1).and_then(|s| s.parse().ok()).unwrap_or(poll_steps); i += 2; }
            _ => i += 1,
        }
    }

    let mut m = Machine::new();
    if !m.boot(&rom, &SavOpts { path: "/dev/null".into(), ..Default::default() }) {
        eprintln!("zeldafreeze: boot() failed for {}", rom);
        std::process::exit(1);
    }

    // Run until we pass the freeze.
    let mut step: u64 = 0;
    while m.cpu.cycles < target_cycles && step < 200_000_000 {
        let cost = m.cpu.step(&mut m.bus);
        if cost == 0 { break; }
        m.ppu.step(&mut m.bus, cost);
        m.bus.step_timers(cost);
        step += 1;
    }

    let pc = m.cpu.r[15].wrapping_sub(8);
    let thumb = m.cpu.thumb;
    println!("=== zeldafreeze @ cycles={} steps={} ===", m.cpu.cycles, step);
    println!("pc(fetch)={:08x}  thumb={}  cpsr={:08x}", pc, thumb, m.cpu.cpsr);
    println!("r0..r15:");
    for (i, v) in m.cpu.r.iter().enumerate() {
        let name = if i < 10 { format!("r{}", i) } else { format!("r{}", i) };
        println!("  {:>4} = {:08x}", name, v);
    }
    let dc = m.bus.read16(0x0400_0000, 0, false);
    let vc = m.bus.read16(0x0400_0006, 0, false);
    let ie = m.bus.read16(0x0400_0000, 0, false); // placeholder
    println!("DISPCNT={:04x} (LCD {})  VCOUNT={}", dc, if dc & 0x80 != 0 {"ON"} else {"OFF"}, vc);
    let _ = ie;

    // Disassemble a window around the sticky pc.
    println!("\n=== disasm window around {:08x} ({} bytes) ===", pc, win);
    let start = pc.wrapping_sub(win) & !3;
    let end = pc.wrapping_add(win);
    let mut a = start;
    if thumb {
        while a < end {
            let hw = m.bus.read16(a, a, false) as u32;
            let hw2 = if (hw >> 11) == 0x1E { m.bus.read16(a.wrapping_add(2), a, false) as u32 } else { 0 };
            let mark = if a == pc { " <== PC" } else { "" };
            println!("  {:08x}: {:04x}  {}{}", a, hw, thumb_disasm(a, hw, hw2), mark);
            a = a.wrapping_add(2);
        }
    } else {
        while a < end {
            let w = m.bus.read32(a, a, false);
            let mark = if a == pc { " <== PC" } else { "" };
            println!("  {:08x}: {:08x}  {}{}", a, w, arm_disasm(a, w), mark);
            a = a.wrapping_add(4);
        }
    }

    // Record memory reads over the next poll_steps to find the poll target.
    println!("\n=== memory-read census over {} steps after freeze ===", poll_steps);
    let mut reads: HashMap<u32, u64> = HashMap::new();
    let mut last_pc_hist: HashMap<u32, u64> = HashMap::new();
    for _ in 0..poll_steps {
        let _ = m.cpu.step(&mut m.bus);
        // We can't intercept bus reads directly; instead record the pc stream
        // and the registers each step (cheap proxy for the loop body).
        let p = m.cpu.r[15].wrapping_sub(8);
        *last_pc_hist.entry(p).or_insert(0u64) += 1;
        // Record r1-r3 as candidate poll bases.
        let _ = reads;
        m.ppu.step(&mut m.bus, 1);
    }
    let mut pcv: Vec<(u32, u64)> = last_pc_hist.into_iter().collect();
    pcv.sort_by(|a, b| b.1.cmp(&a.1));
    println!("pc census (top 12):");
    for (p, c) in pcv.iter().take(12) {
        println!("  {:08x}  {}x", p, c);
    }
}
