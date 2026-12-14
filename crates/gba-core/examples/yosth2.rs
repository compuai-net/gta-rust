use gba_core::machine::{Machine, SavOpts};
use gba_core::disasm::thumb_disasm;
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
    // disasm handler + dump literal pool words
    let mut a = 0x08001ef0u32;
    for _ in 0..48 {
        let hw = m.bus.read16(a, 0, false);
        println!("  {:08x}: {:04x}  {}", a, hw, thumb_disasm(a, hw as u32, 0));
        a += 2;
    }
    println!("--- literal pool words ---");
    for off in (0x08001f70..0x08001fa4).step_by(4) {
        println!("  {:08x}: {:08x}", off, m.bus.read32(off, 0, false));
    }
}
