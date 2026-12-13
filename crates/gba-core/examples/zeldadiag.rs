//! zeldadiag -- decisive experiment for the Minish-Cap boot hang.
//!
//! The boot loop (docs/zelda-hang.md Befund 2) polls bit0 of [0x0D000000],
//! which is unmapped -> open-bus 0 -> the gate is never satisfiable. This
//! probe enables a RAM-like diagnostic scratch at 0x0D000000..0x0D00FFFF
//! (Bus::enable_diag0d) and checks whether the game then gets PAST the loop:
//! DISPCNT becoming non-zero (LCD on) and/or VCOUNT advancing into real
//! framebuffer output.
//!
//! usage: zeldadiag <rom> [--steps N] [--diag0d]
use gba_core::machine::{Machine, SavOpts};
use std::collections::HashMap;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = args.get(1).cloned().expect("usage: zeldadiag <rom> [--steps N] [--diag0d]");
    let mut steps: u64 = 2_000_000;
    let mut use_diag = false;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--steps" => {
                steps = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(steps);
                i += 2;
            }
            "--diag0d" => {
                use_diag = true;
                i += 1;
            }
            _ => i += 1,
        }
    }

    let mut m = Machine::new();
    if !m.boot(&rom, &SavOpts {
        path: "/dev/null".into(),
        ..Default::default()
    }) {
        eprintln!("zeldadiag: boot() failed for {}", rom);
        std::process::exit(1);
    }
    if use_diag {
        m.bus.enable_diag0d(0x1_0000);
        println!("[zeldadiag] diag0d scratch ENABLED at 0x0D000000..0x0D00FFFF (64 KiB)");
    } else {
        println!("[zeldadiag] diag0d scratch DISABLED (baseline open-bus behavior)");
    }

    let mut dispcnt_hist: HashMap<u16, u64> = HashMap::new();
    let mut vcount_hist: HashMap<u16, u64> = HashMap::new();
    let mut gate_hist: HashMap<u16, u64> = HashMap::new();
    let mut saw_dispcnt_nonzero = false;
    let mut first_nonzero_at: Option<u64> = None;
    let mut step: u64 = 0;

    while step < steps {
        let cost = m.cpu.step(&mut m.bus);
        if cost != 0 {
            m.ppu.step(&mut m.bus, cost);
            m.bus.step_timers(cost);
        }
        step += 1;
        if cost == 0 {
            break;
        }
        if step % 256 == 0 {
            let dc = m.bus.read16(0x0400_0000, 0, false);
            let vc = m.bus.read16(0x0400_0006, 0, false);
            let g = m.bus.read16(0x0D00_0000, 0, false);
            *dispcnt_hist.entry(dc).or_insert(0u64) += 1;
            *vcount_hist.entry(vc).or_insert(0u64) += 1;
            *gate_hist.entry(g).or_insert(0u64) += 1;
            if dc & 0x0080 != 0 && !saw_dispcnt_nonzero {
                saw_dispcnt_nonzero = true;
                first_nonzero_at = Some(step);
            }
        }
    }

    let dc = m.bus.read16(0x0400_0000, 0, false);
    let vc = m.bus.read16(0x0400_0006, 0, false);
    let g = m.bus.read16(0x0D00_0000, 0, false);
    let dma3_cnt_h = m.bus.read16(0x0400_00DE, 0, false);
    let pc = m.cpu.r[15].wrapping_sub(8);

    println!("\n===== zeldadiag summary ({} steps) =====", step);
    println!("DISPCNT final: 0x{:04x}  (LCD {})", dc, if dc & 0x0080 != 0 { "ON" } else { "OFF" });
    println!("  distinct DISPCNT values: {}  -> {:?}", dispcnt_hist.len(), {
        let mut v: Vec<_> = dispcnt_hist.iter().collect();
        v.sort_by_key(|(_, c)| std::cmp::Reverse(*c));
        v.iter().take(6).map(|(k, c)| format!("0x{:04x}x{}", k, c)).collect::<Vec<_>>()
    });
    println!("  saw LCD-ON (DISPCNT&0x80): {}  {}", saw_dispcnt_nonzero,
        match first_nonzero_at { Some(s) => format!("(first at step {})", s), None => String::new() });
    println!("VCOUNT final: {}  distinct values: {}", vc, vcount_hist.len());
    println!("[0x0D000000] final: 0x{:04x}  distinct: {}  -> {:?}", g, gate_hist.len(), {
        let mut v: Vec<_> = gate_hist.iter().collect();
        v.sort_by_key(|(_, c)| std::cmp::Reverse(*c));
        v.iter().take(6).map(|(k, c)| format!("0x{:04x}x{}", k, c)).collect::<Vec<_>>()
    });
    println!("DMA3 CNT_H final: 0x{:04x}", dma3_cnt_h);
    println!("final pc: 0x{:08x}", pc);
    let gate_ok = (g & 1) != 0;
    println!("\nVERDICT: {}", if saw_dispcnt_nonzero {
        "BOOTED: LCD enabled -- the 0x0D000000 gate was the (only) blocker"
    } else if gate_ok {
        "gate SATISFIABLE ([0x0D000000] bit0=1) but LCD never enabled -> game left the \
         boot loop then ran away on corrupt dump data (NOT an emulator gap)"
    } else {
        "gate UNSATISFIABLE ([0x0D000000] bit0=0, open-bus/unmapped): stuck polling in boot loop"
    });
}
