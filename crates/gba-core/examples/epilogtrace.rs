//! epilogtrace -- Crash Bandicoot XS BIOS-less freeze: capture every shim
//! IRQ-handler visit (0x140..0x160) with SP/LR snapshots, plus the context
//! around the FIRST PC=0x0C hit (the `b .` trap the CPU spins on).
//!
//! usage: epilogtrace <rom> [max_cycles]
use gba_core::machine::{Machine, SavOpts};
use std::rc::Rc;
use std::cell::RefCell;

type Entry = (u32, u32, u32, u32); // pc, raw, sp, lr

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| "/workspace/romrun/crash.gba".into());
    let max_cycles: u64 = args
        .get(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(700_000);
    let mut m = Machine::new();
    let sav = SavOpts {
        path: "/dev/null".into(),
        ..Default::default()
    };
    assert!(m.boot(&rom, &sav));

    let cap = 1usize << 21;
    let ring: Rc<RefCell<Vec<Entry>>> = Rc::new(RefCell::new(Vec::with_capacity(cap)));
    {
        let ring = ring.clone();
        m.cpu.trace_instr = Some(Box::new(move |pc: u32, raw: u32, r: &[u32; 16], _c: u32| {
            let mut g = ring.borrow_mut();
            g.push((pc, raw, r[13], r[14]));
            if g.len() > cap {
                g.drain(0..(cap >> 1));
            }
        }));
    }
    m.run_to_cycle(max_cycles, 0);

    let g = ring.borrow();
    println!("=== shim IRQ handler visits (pc in 0x140..0x160) ===");
    let mut visits = 0;
    for (i, (pc, raw, sp, lr)) in g.iter().enumerate() {
        if (0x140..0x160).contains(pc) {
            visits += 1;
            println!(
                "[{:>8}] pc={:08x} raw={:08x} sp={:08x} lr={:08x}",
                i, pc, raw, sp, lr
            );
        }
    }
    println!("--- {} visits in ring ---", visits);
    if let Some(pos) = g.iter().position(|(pc, ..)| *pc == 0x0C) {
        println!("=== first PC=0x0C at ring index {} -- 140 entries of context ===", pos);
        let start = pos.saturating_sub(140);
        for i in start..(pos + 5).min(g.len()) {
            let (pc, raw, sp, lr) = g[i];
            println!("[{:>8}] pc={:08x} raw={:08x} sp={:08x} lr={:08x}", i, pc, raw, sp, lr);
        }
    } else {
        println!("=== no PC=0x0C hit within {} cycles ===", max_cycles);
    }
    println!("ring size: {}", g.len());
}

// (window analysis appended via second example -- see epilogwindow.rs)
