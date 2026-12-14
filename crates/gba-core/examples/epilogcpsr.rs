//! epilogcpsr -- Crash XS freeze: ring with CPSR per instruction; dump the
//! three critical windows (Thumb-SWI episode 1, good IRQ run 1, lr=0x0C loop
//! run 3) with state-correct disassembly.
//! usage: epilogcpsr <rom> [max_cycles]
use gba_core::machine::{Machine, SavOpts};
use gba_core::disasm::{arm_disasm, thumb_disasm};
use std::rc::Rc;
use std::cell::RefCell;

type Entry = (u32, u32, u32, u32, u32); // pc, raw, sp, lr, cpsr

fn dump(g: &[Entry], lo: usize, hi: usize, title: &str) {
    println!("\n=== {} (ring idx {}..{}) ===", title, lo, hi);
    for i in lo..hi.min(g.len()) {
        let (pc, raw, sp, lr, cpsr) = g[i];
        let thumb = (cpsr >> 24) & 1 != 0;
        let d = if thumb {
            thumb_disasm(pc, raw & 0xFFFF, raw >> 16)
        } else {
            arm_disasm(pc, raw)
        };
        println!(
            "[{:>7}] {:08x}: {:08x} sp={:08x} lr={:08x} cpsr={:08x} {} T={}  {}",
            i, pc, raw, sp, lr, cpsr, if thumb { "THUMB" } else { "ARM      " },
            (cpsr >> 24) & 1, d
        );
    }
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
            g.push((pc, raw, r[13], r[14], c));
            if g.len() > cap { g.drain(0..(cap >> 1)); }
        }));
    }
    m.run_to_cycle(max_cycles, 0);

    let g = ring.borrow();
    dump(&g, 1820, 1880, "episode 1: Thumb SWI 0x0B @0x0803a94c + aftermath");
    dump(&g, 50470, 50530, "run 1: good VBlank IRQ (lr_irq=0x0802870a)");
    dump(&g, 261790, 261860, "run 3: lr=0x0C loop onset");
    // Where is the first THUMB-state SWI dispatch that lands at 0x08?
    let first08 = g.iter().position(|(pc, ..)| *pc == 0x08);
    println!("\nfirst pc=0x08 visit at ring idx {:?}", first08);
    println!("ring size: {}", g.len());
}
