use gba_core::machine::{Machine, SavOpts};
use gba_core::disasm::thumb_disasm;
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = args.get(1).cloned().expect("usage");
    let mut start: u32 = args.get(2).and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"),16).ok()).unwrap_or(0x08001ae2);
    let mut n: u32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(64);
    let mut m = Machine::new();
    if !m.boot(&rom, &SavOpts { path: "/dev/null".into(), force_type: "".into(), force_size: 0 }) { std::process::exit(1); }
    let mut step: u64 = 0;
    while m.cpu.cycles < 30 * 280_896 && step < 200_000_000 {
        let cost = m.cpu.step(&mut m.bus);
        if cost == 0 { break; }
        m.ppu.step(&mut m.bus, cost);
        m.bus.step_timers(cost);
        step += 1;
    }
    // DMA channel states at freeze
    println!("=== DMA channels @ freeze (30 frames) ===");
    for c in 0..4 {
        let sar = m.bus.read32(0x040000b0 + c as u32*12 + 0, 0, false);
        let dad = m.bus.read32(0x040000b0 + c as u32*12 + 4, 0, false);
        let cntl = m.bus.read16(0x040000b0 + c as u32*12 + 8, 0, false);
        let cnth = m.bus.read16(0x040000b0 + c as u32*12 + 10, 0, false);
        println!("  ch{}: SAR={:08x} DAD={:08x} CNT_L={:04x} CNT_H={:04x} {}", c, sar, dad, cntl, cnth,
            if cnth & 0x8000 != 0 {"ENABLED"} else {"disabled"});
    }
    println!("\n=== state-5 handler continuation @ {:08x} ===", start);
    let mut a = start;
    for _ in 0..n {
        let hw = m.bus.read16(a, 0, false);
        println!("  {:08x}: {:04x}  {}", a, hw, thumb_disasm(a, hw as u32, 0));
        a += 2;
    }
}
