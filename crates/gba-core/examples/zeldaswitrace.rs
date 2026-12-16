//! Zelda boot deep-trace: log SWI dispatches, IME/IE/IF changes, IRQ takes.
//! usage: zeldaswitrace <rom> <bios> [frames=60]
use gba_core::machine::{Machine, SavOpts};

fn real_main() {
    let a: Vec<String> = std::env::args().collect();
    let rom = &a[1];
    let bios = &a[2];
    let frames: u64 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(60);
    let mut m = Machine::new();
    assert!(m.load_bios(bios), "bios load failed");
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot(rom, &sav), "boot failed");

    let mut last_pc: u32 = 0;
    let mut steps: u64 = 0;
    let budget = frames * 280_896;
    while m.cpu.cycles < budget && steps < 200_000_000 {
        let pc = m.cpu.r[15];
        // SWI detection: ARM swi = 0x0F0000xx (top byte 0xEF for ARM cond+swi... actually swi encoding: cond 0x0F in top bits)
        let addr = pc.wrapping_sub(8);
        let w = if m.cpu.thumb {
            let h = m.bus.read16(addr, addr, false);
            if (h & 0xF000) == 0xF000 { m.bus.read16(addr.wrapping_add(2), addr, false) as u32 } else { 0 }
        } else {
            let v = m.bus.read32(addr, addr, false);
            if (v & 0x0F00_0000) == 0x0F00_0000 { v } else { 0 }
        };
        let _ = w;
        let cost = m.cpu.step(&mut m.bus);
        steps += 1;
        if cost == 0 { break; }
        m.ppu.step(&mut m.bus, cost);
        m.bus.step_timers(cost);
        let new_pc = m.cpu.r[15];
        if new_pc.wrapping_sub(8) != last_pc || steps % 100000 == 0 {
            let ie = m.bus.read16(0x0400_0200, 0, false);
            let iflg = m.bus.read16(0x0400_0202, 0, false);
            let ime = m.cpu.ime as u32;
            let iw = m.cpu.intr_wait_active as u32;
            if steps % 100000 == 0 || (new_pc.wrapping_sub(8) != last_pc && steps < 50) {
                println!("step={:>10} cyc={:>11} pc={:08x} thumb={} ime={} ie={:04x} if={:04x} iwait={} iwmask={:04x}",
                    steps, m.cpu.cycles, new_pc.wrapping_sub(8), m.cpu.thumb, ime, ie, iflg, iw, m.cpu.intr_wait_mask);
            }
            last_pc = new_pc;
        }
    }
    println!("done steps={} cycles={} pc={:08x}", steps, m.cpu.cycles, m.cpu.r[15]);
}

fn main() {
    let child = std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(real_main)
        .expect("spawn big-stack thread");
    match child.join() {
        Ok(()) => {}
        Err(_) => std::process::exit(101),
    }
}
