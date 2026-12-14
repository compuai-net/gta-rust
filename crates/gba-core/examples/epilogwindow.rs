//! epilogwindow -- Crash XS freeze: what leads the CPU into the BIOS region
//! (0x00..0x400) between the good IRQ epilogue (run 2) and the lr=0x0C loop.
//! usage: epilogwindow <rom> [max_cycles]
use gba_core::machine::{Machine, SavOpts};
use gba_core::disasm::{arm_disasm, thumb_disasm};
use std::rc::Rc;
use std::cell::RefCell;

type Entry = (u32, u32, u32, u32); // pc, raw, sp, lr

fn dis(pcs: u32, raw: u32, thumb: bool) -> String {
    if thumb { thumb_disasm(pcs, raw & 0xFFFF, raw >> 16) } else { arm_disasm(pcs, raw) }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = args.get(1).cloned().unwrap_or_else(|| "/workspace/romrun/crash.gba".into());
    let max_cycles: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(700_000);
    let mut m = Machine::new();
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot(&rom, &sav));

    let cap = 1usize << 21;
    let ring: Rc<RefCell<Vec<Entry>>> = Rc::new(RefCell::new(Vec::with_capacity(cap)));
    {
        let ring = ring.clone();
        m.cpu.trace_instr = Some(Box::new(move |pc: u32, raw: u32, r: &[u32; 16], c: u32| {
            let mut g = ring.borrow_mut();
            // c = cpsr: bit 24 = Thumb state
            g.push((pc, raw, r[13], r[14]));
            if g.len() > cap { g.drain(0..(cap >> 1)); }
        }));
    }
    m.run_to_cycle(max_cycles, 0);
    let thumb_state = (m.cpu.cpsr >> 24) & 1 != 0;

    let g = ring.borrow();
    // All BIOS-region visits (pc < 0x400), with context for the first one.
    let bios_visits: Vec<usize> = g.iter().enumerate().filter(|(_, (pc, ..))| *pc < 0x400).map(|(i, _)| i).collect();
    println!("=== BIOS-region (pc<0x400) visits: {} total ===", bios_visits.len());
    // Group consecutive visits into episodes.
    let mut episodes: Vec<Vec<usize>> = Vec::new();
    for &i in &bios_visits {
        if let Some(last) = episodes.last_mut() {
            if i == *last.last().unwrap() + 1 || i == *last.last().unwrap() + 2 {
                last.push(i);
                continue;
            }
        }
        episodes.push(vec![i]);
    }
    println!("--- {} episodes ---", episodes.len());
    for (ei, ep) in episodes.iter().enumerate() {
        let start = ep[0];
        let ctx_start = start.saturating_sub(30);
        println!("\n### episode {} (ring idx {}..{}, {} entries) ###", ei, ep[0], ep[ep.len()-1], ep.len());
        println!("--- 30 entries of context before ---");
        for i in ctx_start..start {
            let (pc, raw, sp, lr) = g[i];
            // Thumb if pc odd or... use cpsr-independent guess: raw width unknown; dump both.
            println!("[{:>8}] pc={:08x} raw={:08x} sp={:08x} lr={:08x}  arm: {}", i, pc, raw, sp, lr, arm_disasm(pc, raw));
        }
        println!("--- the BIOS-region visit(s) ---");
        for &i in ep.iter().take(12) {
            let (pc, raw, sp, lr) = g[i];
            println!("[{:>8}] pc={:08x} raw={:08x} sp={:08x} lr={:08x}  arm: {}", i, pc, raw, sp, lr, arm_disasm(pc, raw));
        }
        if ei >= 5 { println!("... (further episodes omitted)"); break; }
    }

    // Disassemble the game IRQ handler (0x03000000) and delay func (0x08000720).
    println!("\n=== game IRQ handler words @0x03000000 (16 instrs) ===");
    for k in 0..16 {
        let a = 0x0300_0000u32 + k * 4;
        let w = m.bus.read32(a, 0, false);
        println!("  {:08x}: {:08x}  {}", a, w, arm_disasm(a, w));
    }
    println!("\n=== delay function words @0x08000720 (16 instrs) ===");
    for k in 0..16 {
        let a = 0x0800_0720u32 + k * 4;
        let w = m.bus.read32(a, 0, false);
        println!("  {:08x}: {:08x}  {}", a, w, arm_disasm(a, w));
    }
    println!("\n=== shim words: 0x00/0x08/0x0C/0x140..0x15C ===");
    for a in [0x00u32, 0x04, 0x08, 0x0C, 0x10, 0x140, 0x144, 0x148, 0x14C, 0x150, 0x154] {
        let w = m.bus.read32(a, 0, false);
        println!("  {:08x}: {:08x}  {}", a, w, arm_disasm(a, w));
    }
    println!("\nfinal cpsr={:08x} thumb={}", m.cpu.cpsr, thumb_state);
}
