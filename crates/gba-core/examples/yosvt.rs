//! yosvt -- read the Yoshi IRQ jump table @0x030021c0 and disassemble the
//! VBlank per-frame handler it dispatches to.
use gba_core::machine::{Machine, SavOpts};
use gba_core::disasm::arm_disasm;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = args.get(1).cloned().expect("usage");
    let mut m = Machine::new();
    if !m.boot(&rom, &SavOpts { path: "/dev/null".into(), force_type: "".into(), force_size: 0 }) { std::process::exit(1); }
    let mut step: u64 = 0;
    while m.cpu.cycles < 70_000_000 && step < 400_000_000 {
        let cost = m.cpu.step(&mut m.bus);
        if cost == 0 { break; }
        m.ppu.step(&mut m.bus, cost);
        m.bus.step_timers(cost);
        step += 1;
    }
    println!("--- jump table @ 0x030021c0 (16 entries) ---");
    for i in 0..16 {
        let e = m.bus.read32(0x030021c0 + i * 4, 0, false);
        println!("  [{}] {:08x} -> {:08x}", i, 0x030021c0 + i * 4, e);
    }
    // VBlank case (bit0) dispatched with r2=4 -> entry[1] = [0x030021c4].
    let vblank_fn = m.bus.read32(0x030021c4, 0, false);
    println!("\n--- VBlank per-frame handler @ {:08x} ---", vblank_fn);
    let mut a = vblank_fn & !3;
    for _ in 0..50 {
        let w = m.bus.read32(a, 0, false);
        println!("  {:08x}: {:08x}  {}", a, w, arm_disasm(a, w));
        a += 4;
    }
}
