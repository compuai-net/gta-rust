//! yosirq -- Yoshi freeze: dump DISPSTAT, the IWRAM IRQ handler address at
//! 0x03007ffC, disassemble the handler, and watch IF/flag transitions over a
//! window to see whether VBlank IRQs fire at all.
//! usage: yosirq <rom> [--cycles N] [--watch N]
use gba_core::machine::{Machine, SavOpts};
use gba_core::disasm::{arm_disasm, thumb_disasm};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = args.get(1).cloned().expect("usage: yosirq <rom> [--cycles N] [--watch N]");
    let mut target: u64 = 70_000_000;
    let mut watch: u64 = 8_000_000;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--cycles" => { target = args.get(i+1).and_then(|s| s.parse().ok()).unwrap_or(target); i += 2; }
            "--watch" => { watch = args.get(i+1).and_then(|s| s.parse().ok()).unwrap_or(watch); i += 2; }
            _ => i += 1,
        }
    }
    let mut m = Machine::new();
    if !m.boot(&rom, &SavOpts { path: "/dev/null".into(), force_type: "".into(), force_size: 0 }) {
        eprintln!("boot failed"); std::process::exit(1);
    }
    let mut step: u64 = 0;
    while m.cpu.cycles < target && step < 400_000_000 {
        let cost = m.cpu.step(&mut m.bus);
        if cost == 0 { break; }
        m.ppu.step(&mut m.bus, cost);
        m.bus.step_timers(cost);
        step += 1;
    }
    let dispstat = m.bus.read16(0x0400_0004, 0, false);
    let disp = m.bus.read16(0x0400_0000, 0, false);
    println!("DISPCNT={:04x} DISPSTAT={:04x} (VBlankIrqEn bit3={} HBlankIrqEn bit4={})",
        disp, dispstat, (dispstat>>3)&1, (dispstat>>4)&1);
    let handler = m.bus.read32(0x0300_7ffc, 0, false);
    println!("IRQ handler @0x03007ffc = {:08x} (thumb={})", handler, handler & 1);
    // Disassemble the handler.
    let haddr = handler & !1;
    let thumb = handler & 1 != 0;
    println!("--- handler disasm @ {:08x} ---", haddr);
    let mut a = haddr;
    for _ in 0..40 {
        let hw = m.bus.read16(a, 0, false);
        let w = m.bus.read32(a, 0, false);
        if thumb {
            let (half, _) = (hw, hw);
            // thumb_disasm expects (addr, halfword)? use it
            let s = thumb_disasm(a, hw as u32, 0);
            println!("  {:08x}: {:04x}  {}", a, hw, s);
        } else {
            let s = arm_disasm(a, w);
            println!("  {:08x}: {:08x}  {}", a, w, s);
            a += 4;
            continue;
        }
        a += 2;
    }
    // Watch IF transitions + flag.
    let mut last_if = m.bus.read16(0x0400_0202, 0, false);
    let mut if_set_count: u64 = 0;
    let watch_end = m.cpu.cycles + watch;
    while m.cpu.cycles < watch_end && step < 800_000_000 {
        let cost = m.cpu.step(&mut m.bus);
        if cost == 0 { break; }
        m.ppu.step(&mut m.bus, cost);
        m.bus.step_timers(cost);
        step += 1;
        let ifl = m.bus.read16(0x0400_0202, 0, false);
        if ifl != last_if {
            if ifl & 1 != 0 && last_if & 1 == 0 { if_set_count += 1; }
            if if_set_count <= 5 { println!("  IF {:04x}->{:04x} @ cyc={} (VBlank rising={})", last_if, ifl, m.cpu.cycles, (ifl&1!=0 && last_if&1==0)); }
            last_if = ifl;
        }
    }
    println!("--- watch done: {} VBlank-rising edges of IF seen ---", if_set_count);
}
