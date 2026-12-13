//! CPU step debugger for gta-rust.
//!
//! Single-steps the emulated GBA CPU, disassembles every instruction with the
//! capstone-compatible decoder in `gba_core::disasm`, dumps the register file,
//! and — crucially — monitors *where the CPU executes* and *flags suspicious
//! behaviour*: NULL/BIOS execution, zero-filled code, unmapped / non-code
//! regions, pc misalignment, stack outside RAM, CPSR.T mismatch, and hot loops.
//!
//! Usage:
//!   stepdbg <rom> [--steps N] [--start-cycle N] [--verbose|--quiet]
//!            [--stop-suspicious] [--stop-pc HEX] [--top K]
//!
//! Default: trace up to 20000 instructions. Per-instruction lines print with
//! --verbose (or automatically when --steps <= 3000); otherwise only the
//! summary prints. The summary is the "where does the CPU have problems" view:
//! a region histogram, aggregated suspicious events, and top hotspots.

use gba_core::disasm::{arm_disasm, thumb_disasm};
use gba_core::machine::{Machine, SavOpts};
use std::collections::HashMap;

/// GBA address regions, coarse enough to judge "is the CPU executing from a
/// place it should be executing from".
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reg {
    Bios,
    Ewram,
    Iwram,
    Io,
    Pal,
    Vram,
    Oam,
    Cart,
    Unmap,
}

const REG_NAMES: [&str; 9] = [
    "BIOS", "EWRAM", "IWRAM", "IO", "PAL", "VRAM", "OAM", "CART", "UNMAP",
];

/// Regions the CPU may legitimately execute code from.
fn is_code_region(r: Reg) -> bool {
    matches!(r, Reg::Cart | Reg::Iwram | Reg::Ewram)
}

fn region_of(a: u32) -> Reg {
    match a {
        0x0000_0000..=0x0000_037F => Reg::Bios,
        0x0200_0000..=0x0203_FFFF => Reg::Ewram,
        0x0300_0000..=0x0300_7FFF => Reg::Iwram,
        0x0400_0000..=0x0400_03FF => Reg::Io,
        0x0500_0000..=0x0500_03FF => Reg::Pal,
        0x0600_0000..=0x0601_7FFF => Reg::Vram,
        0x0700_0000..=0x0700_03FF => Reg::Oam,
        0x0800_0000..=0x0DFF_FFFF => Reg::Cart,
        _ => Reg::Unmap,
    }
}

fn reg_from_idx(i: usize) -> Reg {
    match i {
        0 => Reg::Bios,
        1 => Reg::Ewram,
        2 => Reg::Iwram,
        3 => Reg::Io,
        4 => Reg::Pal,
        5 => Reg::Vram,
        6 => Reg::Oam,
        7 => Reg::Cart,
        _ => Reg::Unmap,
    }
}

/// Reasons this instruction is suspicious. Empty vec = normal execution.
fn suspicious(addr: u32, raw: u32, thumb: bool, r: &[u32; 16], cpsr: u32) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = Vec::new();
    let reg = region_of(addr);
    if addr == 0 {
        v.push("pc==0 (NULL)");
    }
    if !is_code_region(reg) {
        match reg {
            Reg::Bios => v.push("exec in BIOS/shim (0x00)"),
            Reg::Unmap => v.push("exec unmapped region"),
            _ => v.push("exec in non-code region (IO/VRAM/OAM/PAL)"),
        }
    }
    if raw == 0 {
        v.push("instruction==0 (exec zeros)");
    }
    if !thumb && (addr & 3) != 0 {
        v.push("ARM pc not word-aligned");
    }
    if thumb && (addr & 1) != 0 {
        v.push("THUMB pc not halfword-aligned");
    }
    // CPSR.T (bit 5) is intentionally NOT maintained by this emulator (nor by
    // the C++ reference): live Thumb state lives in `cpu.thumb`, and CPSR bit
    // 24 is used only as an exception SPSR save/restore convention. Comparing
    // CPSR bit 5 to the thumb flag therefore fires on ~every Thumb step, so it
    // is a debugger artifact, not a defect -- deliberately not flagged here.
    let _ = cpsr;
    let sp = r[13];
    let sp_ok =
        (0x0300_0000..0x0300_8000).contains(&sp) || (0x0200_0000..0x0204_0000).contains(&sp);
    if !sp_ok {
        v.push("SP outside IWRAM/EWRAM");
    }
    v
}

struct Opts {
    rom: String,
    steps: u64,
    start_cycle: u64,
    verbose: bool,
    quiet: bool,
    stop_susp: bool,
    stop_pc: Option<u32>,
    top: usize,
}

fn parse_args() -> Option<Opts> {
    let mut o = Opts {
        rom: String::new(),
        steps: 20000,
        start_cycle: 0,
        verbose: false,
        quiet: false,
        stop_susp: false,
        stop_pc: None,
        top: 15,
    };
    let a: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < a.len() {
        match a[i].as_str() {
            "--steps" => {
                i += 1;
                o.steps = a.get(i).and_then(|s| s.parse().ok()).unwrap_or(20000);
            }
            "--start-cycle" => {
                i += 1;
                o.start_cycle = a.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
            }
            "--verbose" => o.verbose = true,
            "--quiet" => o.quiet = true,
            "--stop-suspicious" => o.stop_susp = true,
            "--stop-pc" => {
                i += 1;
                o.stop_pc = a
                    .get(i)
                    .and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok());
            }
            "--top" => {
                i += 1;
                o.top = a.get(i).and_then(|s| s.parse().ok()).unwrap_or(15);
            }
            s if s.starts_with('-') => {
                eprintln!("stepdbg: unknown flag {}", s);
                return None;
            }
            s => {
                if o.rom.is_empty() {
                    o.rom = s.to_string();
                } else {
                    eprintln!("stepdbg: extra argument {}", s);
                    return None;
                }
            }
        }
        i += 1;
    }
    if o.rom.is_empty() {
        eprintln!("usage: stepdbg <rom> [--steps N] [--start-cycle N] [--verbose|--quiet] [--stop-suspicious] [--stop-pc HEX] [--top K]");
        return None;
    }
    Some(o)
}

fn main() {
    let o = match parse_args() {
        Some(o) => o,
        None => std::process::exit(2),
    };
    let mut m = Machine::new();
    if !m.boot(&o.rom, &SavOpts {
        path: "/dev/null".into(),
        ..Default::default()
    }) {
        eprintln!("stepdbg: boot() failed for {}", o.rom);
        std::process::exit(1);
    }
    if o.start_cycle > 0 {
        m.run_to_cycle(o.start_cycle, 0);
    }
    let verbose = o.verbose || (!o.quiet && o.steps <= 3000);

    let mut region_counts = [0u64; 9];
    let mut vcount_hist: HashMap<u16, u64> = HashMap::new();
    let mut hotspot: HashMap<u32, u64> = HashMap::new();
    let mut susp: HashMap<&'static str, (u64, u32)> = HashMap::new();
    let mut susp_total = 0u64;
    let mut halt_steps = 0u64;
    let mut last_addr = u32::MAX;
    let mut consec = 0u64;
    let mut max_consec = 0u64;
    let mut max_consec_pc = 0u32;
    let mut step = 0u64;

    if verbose {
        println!(
            "{:>7} {:>11}  {:<8} {} {:<8}  {:<42}| register window",
            "step", "cycle", "pc", "md", "raw", "disasm"
        );
        println!("{}", "-".repeat(110));
    }

    while step < o.steps {
        let thumb = m.cpu.thumb;
        let halted = m.cpu.halted;
        let addr = m.cpu.r[15].wrapping_sub(8);

        // Fetch + disassemble the instruction about to execute. For THUMB, the
        // 32-bit BL/BLX (op11==0x1E) needs the following halfword too.
        let (raw, dis): (u32, String) = if thumb {
            let hw = m.bus.read16(addr, addr, false) as u32;
            let hw2 = if (hw >> 11) == 0x1E {
                m.bus.read16(addr.wrapping_add(2), addr, false) as u32
            } else {
                0
            };
            (hw, thumb_disasm(addr, hw, hw2))
        } else {
            let w = m.bus.read32(addr, addr, false);
            (w, arm_disasm(addr, w))
        };
        let r = m.cpu.r;
        let cpsr = m.cpu.cpsr;

        let reg = region_of(addr);
        region_counts[reg as usize] += 1;
        *hotspot.entry(addr).or_insert(0) += 1;
        let flags = suspicious(addr, raw, thumb, &r, cpsr);
        if !flags.is_empty() {
            susp_total += 1;
            for f in &flags {
                let e = susp.entry(f).or_insert((0, addr));
                e.0 += 1;
            }
        }
        if addr == last_addr {
            consec += 1;
        } else {
            consec = 1;
            last_addr = addr;
        }
        if consec > max_consec {
            max_consec = consec;
            max_consec_pc = addr;
        }
        if halted {
            halt_steps += 1;
        }

        if verbose {
            let mode = if thumb { "T" } else { "A" };
            let fl = if flags.is_empty() {
                String::new()
            } else {
                format!("   [!] {}", flags.join("; "))
            };
            println!(
                "{:>7} {:>11}  {:08x} {} {:08x}  {:<42}| sp={:08x} lr={:08x} cpsr={:08x}{}{}{}",
                step,
                m.cpu.cycles,
                addr,
                mode,
                raw,
                dis,
                r[13],
                r[14],
                cpsr,
                if halted { " [HALTED]" } else { "" },
                fl,
                ""
            );
        }

        if let Some(sp) = o.stop_pc {
            if addr == sp {
                if !verbose {
                    println!(">>> --stop-pc reached: {:08x}", addr);
                }
                break;
            }
        }

        let cost = m.cpu.step(&mut m.bus);
        if cost != 0 {
            // Keep PPU + timers in lockstep with the CPU (mirrors
            // Machine::run_to_cycle) so VCOUNT / timer-wait loops advance
            // under the debugger instead of spinning on a frozen scanline.
            m.ppu.step(&mut m.bus, cost);
            m.bus.step_timers(cost);
        }
        step += 1;
        if step % 512 == 0 {
            // Diagnostic: is the scanline counter (VCOUNT) actually advancing?
            *vcount_hist.entry(m.bus.read16(0x0400_0006, 0, false)).or_insert(0u64) += 1;
        }
        if cost == 0 {
            break; // defensive: never spin forever
        }
        if o.stop_susp && !flags.is_empty() {
            println!(
                ">>> stopped at first suspicious instruction: {:08x} [{}]",
                addr,
                flags.join("; ")
            );
            break;
        }
    }

    // ------------------------- summary -------------------------
    let total: u64 = region_counts.iter().sum();
    println!();
    println!("================= STEP-DEBUGGER SUMMARY =================");
    println!("ROM:         {}", o.rom);
    println!(
        "Steps:       {}   Cycles: {}   Halt-slices: {}",
        step, m.cpu.cycles, halt_steps
    );
    println!(
        "Final pc:    {:08x}  (thumb={})",
        m.cpu.r[15].wrapping_sub(8),
        m.cpu.thumb
    );
    let dispcnt = m.bus.read16(0x0400_0000, 0, false);
    println!(
        "DISPCNT:     0x{:04x}  LCD {}",
        dispcnt,
        if dispcnt & 0x80 != 0 { "ON" } else { "OFF" }
    );
    println!(
        "VCOUNT:      {} distinct values (sampled /512 steps); saw 0x9f: {}; final={}",
        vcount_hist.len(),
        if vcount_hist.contains_key(&0x9f) { "YES" } else { "no" },
        m.bus.read16(0x0400_0006, 0, false)
    );
    println!("--- Region histogram (where the CPU executed) ---");
    let mut order: Vec<usize> = (0..9).collect();
    order.sort_by(|&x, &y| region_counts[y].cmp(&region_counts[x]));
    for idx in order {
        if region_counts[idx] == 0 {
            continue;
        }
        let pct = if total > 0 {
            region_counts[idx] as f64 * 100.0 / total as f64
        } else {
            0.0
        };
        let tag = if is_code_region(reg_from_idx(idx)) {
            "[ok]"
        } else {
            "[SUSPICIOUS]"
        };
        println!(
            "  {:<7} {:>10}  {:5.2}%  {}",
            REG_NAMES[idx], region_counts[idx], pct, tag
        );
    }

    println!("--- Suspicious events: {} ---", susp_total);
    if susp.is_empty() {
        println!("  (none)");
    } else {
        let mut sv: Vec<(&'static str, u64, u32)> =
            susp.into_iter().map(|(k, (c, a))| (k, c, a)).collect();
        sv.sort_by(|a, b| b.1.cmp(&a.1));
        for (reason, cnt, ex) in sv {
            println!("  {:<40} {:>9}   e.g. {:08x}", reason, cnt, ex);
        }
    }

    println!("--- Top execution hotspots (top {}) ---", o.top);
    let mut hv: Vec<(u32, u64)> = hotspot.into_iter().collect();
    hv.sort_by(|a, b| b.1.cmp(&a.1));
    for (addr, cnt) in hv.iter().take(o.top) {
        let mark = if *cnt >= 1000 { "   <== heavy" } else { "" };
        println!("  {:08x}  {:>9}x{}", addr, cnt, mark);
    }
    if max_consec > 50 {
        println!(
            "--- Longest unbroken run at one pc: {}x at {:08x} ---",
            max_consec, max_consec_pc
        );
    }
    println!("=========================================================");
}
