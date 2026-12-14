//! castprof -- PC-histogram profile of an early-boot hang.
//!
//! Steps the machine exactly like run_frame (cpu.step loop; the PPU/IO side
//! is driven lazily through MMIO reads, same as run_to_cycle), sampling the
//! PC every --every cycles into a histogram, plus a DISPCNT transition log
//! and a window of recent sampled PCs with disassembly.
//!
//! usage: castprof <rom> [--cycles N] [--every K] [--win N]
use gba_core::machine::{Machine, SavOpts};
use gba_core::disasm::{arm_disasm, thumb_disasm};
use std::collections::HashMap;

fn region_name(a: u32) -> &'static str {
    match a {
        0x0000_0000..=0x0000_037F => "BIOS",
        0x0200_0000..=0x0203_FFFF => "EWRAM",
        0x0300_0000..=0x0300_7FFF => "IWRAM",
        0x0400_0000..=0x0400_03FF => "IO",
        0x0500_0000..=0x0500_03FF => "PAL",
        0x0600_0000..=0x0601_7FFF => "VRAM",
        0x0700_0000..=0x0700_03FF => "OAM",
        0x0800_0000..=0x0DFF_FFFF => "CART",
        _ => "UNMAP",
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = args
        .get(1)
        .cloned()
        .expect("usage: castprof <rom> [--cycles N] [--every K] [--win N]");
    let mut budget: u64 = 168_537_600; // 600 frames default
    let mut every: u64 = 4096;
    let mut win: usize = 48;
    let mut latch_lo: u32 = 0;
    let mut latch_hi: u32 = 0;
    let mut latch_ring_n: usize = 96;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--cycles" => { budget = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(budget); i += 2; }
            "--every"  => { every  = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(every).max(1); i += 2; }
            "--win"    => { win    = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(win).clamp(4, 512); i += 2; }
            "--latch"  => { // --latch <lo-hex> <hi-hex> [ring]
                let lo = args.get(i + 1).and_then(|x| u32::from_str_radix(x.trim_start_matches("0x"), 16).ok());
                let hi = args.get(i + 2).and_then(|x| u32::from_str_radix(x.trim_start_matches("0x"), 16).ok());
                if let (Some(lo), Some(hi)) = (lo, hi) { latch_lo = lo; latch_hi = hi; i += 3; } else { i += 1; }
                if let Some(n) = args.get(i).and_then(|s| s.parse::<usize>().ok()) { latch_ring_n = n.clamp(8, 1024); i += 1; }
            }
            _ => i += 1,
        }
    }

    let mut m = Machine::new();
    if !m.boot(&rom, &SavOpts { path: "/dev/null".into(), ..Default::default() }) {
        eprintln!("castprof: boot() failed for {}", rom);
        std::process::exit(1);
    }

    let mut hist: HashMap<u32, u64> = HashMap::new();
    let mut samples: u64 = 0;
    let mut last_dc: u16 = u16::MAX;
    let mut dc_trans: Vec<(u64, u16)> = Vec::new();
    let mut recent: Vec<(u64, u32, u32, bool)> = Vec::new(); // (cycle, pc, raw, thumb)
    let mut lring: Vec<(u64, u32, u32, bool)> = Vec::new();
    let mut latched: Option<u64> = None;
    let target = m.cpu.cycles + budget;
    let mut next_sample = m.cpu.cycles;

    while m.cpu.cycles < target {
        let c = m.cpu.step(&mut m.bus);
        if c == 0 {
            break;
        }
        // Mirror run_to_cycle exactly (minus the audio ring, which is
        // output-only): the PPU must advance or VCOUNT freezes and every
        // VCOUNT/DISPSTAT wait loop becomes an artificial hang.
        m.ppu.step(&mut m.bus, c);
        m.bus.step_timers(c);
        if m.cpu.cycles >= next_sample {
            next_sample = m.cpu.cycles + every;
            let thumb = m.cpu.thumb;
            let addr = m.cpu.r[15].wrapping_sub(8);
            *hist.entry(addr).or_insert(0) += 1;
            samples += 1;
            let raw = if thumb {
                m.bus.read16(addr, addr, false) as u32
            } else {
                m.bus.read32(addr, addr, false)
            };
            recent.push((m.cpu.cycles, addr, raw, thumb));
            if recent.len() > win {
                recent.remove(0);
            }
            if latch_hi > latch_lo && addr >= latch_lo && addr <= latch_hi && latched.is_none() {
                latched = Some(m.cpu.cycles);
                // snapshot: the recent window IS the lead-up (sampling-rate bound)
                lring = recent.clone();
                println!("--- LATCH: first exec {:08x}..{:08x} at cycle {} ---", latch_lo, latch_hi, m.cpu.cycles);
                for (cy, a, r, t) in &lring {
                    let dis = if *t {
                        let hw2 = if (*r >> 11) == 0x1E { m.bus.read16(a.wrapping_add(2), *a, false) as u32 } else { 0 };
                        format!("T {:08x} {:04x} {}", a, r, thumb_disasm(*a, *r, hw2))
                    } else {
                        format!("A {:08x} {:08x} {}", a, r, arm_disasm(*a, *r))
                    };
                    println!("  {:>10} {}", cy, dis);
                }
                // keep running a short tail to see whether the state is absorbing
                let tail_end = m.cpu.cycles + 200_000;
                let mut tc = 0u64;
                while m.cpu.cycles < tail_end {
                    let c = m.cpu.step(&mut m.bus);
                    if c == 0 { break; }
                    m.ppu.step(&mut m.bus, c);
                    m.bus.step_timers(c);
                    tc += 1;
                    if tc % 20_000 == 0 {
                        let a = m.cpu.r[15].wrapping_sub(8);
                        println!("  tail: cycle {:>10} pc={:08x} sp={:08x} lr={:08x}", m.cpu.cycles, a, m.cpu.r[13], m.cpu.r[14]);
                    }
                }
                println!("  tail done: {} steps, final pc={:08x}", tc, m.cpu.r[15].wrapping_sub(8));
                break;
            }
            let dc = m.bus.read16(0x0400_0000, 0, false);
            if dc != last_dc && dc_trans.len() < 32 {
                dc_trans.push((m.cpu.cycles, dc));
            }
            last_dc = dc;
        }
    }

    println!("=== castprof: {} ===", rom);
    println!("budget={} cycles, sampled every {} -> {} samples", budget, every, samples);

    let mut v: Vec<(&u32, &u64)> = hist.iter().collect();
    v.sort_by(|a, b| b.1.cmp(a.1));
    println!("--- top-25 PC histogram ---");
    for (addr, n) in v.iter().take(25) {
        let pct = 100.0 * **n as f64 / samples.max(1) as f64;
        println!("  {:08x} {:<6} {:>7} {:5.2}%", addr, region_name(**addr), n, pct);
    }

    println!("--- last {} sampled PCs (with disasm) ---", recent.len());
    for (cy, addr, raw, thumb) in &recent {
        let dis = if *thumb {
            let hw2 = if (*raw >> 11) == 0x1E {
                m.bus.read16(addr.wrapping_add(2), *addr, false) as u32
            } else {
                0
            };
            format!("T {}", thumb_disasm(*addr, *raw, hw2))
        } else {
            format!("A {}", arm_disasm(*addr, *raw))
        };
        println!("  {:>10} {:08x} {:08x} {}", cy, addr, raw, dis);
    }

    println!("--- final register state ---");
    for i in 0..16 {
        println!("  r{:2} = {:08x}", i, m.cpu.r[i]);
    }
    let r1 = m.cpu.r[1];
    let b = m.bus.read8(r1, r1, false);
    let h = m.bus.read16(r1, r1, false);
    println!("  [r1={:08x}] ({}) byte={:02x} halfword={:04x}", r1, region_name(r1), b, h);
    println!("  live IO: DISPCNT={:04x} DISPSTAT={:04x} VCOUNT={:04x} KEYINPUT={:04x}IME={:04x}",
        m.bus.read16(0x0400_0000, 0, false),
        m.bus.read16(0x0400_0004, 0, false),
        m.bus.read16(0x0400_0006, 0, false),
        m.bus.read16(0x0400_0130, 0, false) /* KEYINPUT */,
        m.bus.read16(0x0400_0204, 0, false));

    println!("--- DISPCNT transitions ({} seen) ---", dc_trans.len());
    for (cy, dc) in &dc_trans {
        println!("  cycle {:>10}: {:04x}", cy, dc);
    }
    if dc_trans.is_empty() {
        println!("  (none -- LCD never enabled)");
    }
}
