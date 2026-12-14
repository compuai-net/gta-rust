//! yosth -- disassemble the Yoshi VBlank per-frame handler (Thumb) @0x08001ef0.
use gba_core::machine::{Machine, SavOpts};
use gba_core::disasm::thumb_disasm;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = args.get(1).cloned().expect("usage");
    let mut start: u32 = 0x08001ef0;
    let mut n: u32 = 60;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--start" => { start = u32::from_str_radix(args.get(i+1).unwrap().trim_start_matches("0x"), 16).unwrap(); i += 2; }
            "--n" => { n = args.get(i+1).and_then(|s| s.parse().ok()).unwrap_or(n); i += 2; }
            _ => i += 1,
        }
    }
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
    println!("--- VBlank handler (Thumb) @ {:08x} ---", start);
    let mut a = start;
    for _ in 0..n {
        let hw = m.bus.read16(a, 0, false);
        println!("  {:08x}: {:04x}  {}", a, hw, thumb_disasm(a, hw as u32, 0));
        a += 2;
    }
}
