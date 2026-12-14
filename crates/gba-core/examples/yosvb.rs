//! yosvb -- Yoshi VBlank-dynamics probe: per-frame state byte, DISPSTAT,
//! IE/IF/IME, all DMA channels. Detects the freeze and dumps the CPU PC loop.
use gba_core::machine::{Machine, SavOpts};
use gba_core::disasm::thumb_disasm;

const STATE: u32 = 0x03006af6;   // VBlank state-machine byte
const SKIP:  u32 = 0x03006b00;   // r5+0x4900 skip flag checked by state-5 handler
const POLL:  u32 = 0x030069bc;   // main-loop polled flag
const DISP:  u32 = 0x04000004;
const IE:    u32 = 0x04000200;
const IF:    u32 = 0x04000202;
const IME:   u32 = 0x04000208;
const DMA:   u32 = 0x040000b0;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = args.get(1).cloned().expect("usage: yosvb <rom>");
    let mut m = Machine::new();
    if !m.boot(&rom, &SavOpts { path: "/dev/null".into(), force_type: "".into(), force_size: 0 }) { std::process::exit(1); }

    let mut last_state = u32::MAX;
    let mut stable = 0u32;
    let mut step: u64 = 0;
    let mut frame = 0u64;
    let mut frozen_dumped = false;

    while m.cpu.cycles < 60 * 280_896 && step < 400_000_000 {
        let cost = m.cpu.step(&mut m.bus);
        if cost == 0 { break; }
        m.ppu.step(&mut m.bus, cost);
        m.bus.step_timers(cost);
        step += 1;

        if step % 280_896 == 0 {
            frame += 1;
            let st = m.bus.read8(STATE, 0, false) as u32;
            let sk = m.bus.read8(SKIP, 0, false);
            let pl = m.bus.read8(POLL, 0, false);
            let dp = m.bus.read16(DISP, 0, false);
            let ie = m.bus.read16(IE, 0, false);
            let iff = m.bus.read16(IF, 0, false);
            let ime = m.bus.read16(IME, 0, false);
            if st != last_state { stable = 0; } else { stable += 1; }
            last_state = st;

            // DMA summary: for each ch, CNT_H enable/timing + CNT_L
            let mut dma = String::new();
            for c in 0..4 {
                let b = DMA + c as u32 * 12;
                let cl = m.bus.read16(b + 8, 0, false);
                let ch = m.bus.read16(b + 10, 0, false);
                let en = if ch & 0x8000 != 0 { "E" } else { "-" };
                let t = (ch >> 12) & 3;
                dma.push_str(&format!(" c{}{}t{}:{:04x}", c, en, t, cl));
            }
            println!("f{:3} st={:2} sk={} pl={} DISP={:04x} IE={:04x} IF={:04x} IME={} |{}",
                frame, st, sk, pl, dp, ie, iff, ime & 1, dma);

            // Once state is stable for 20 frames, we are frozen: dump PC loop.
            if stable == 20 && !frozen_dumped {
                frozen_dumped = true;
                println!("\n=== FROZEN at frame {} (state {} stable 20 frames) ===", frame, st);
                println!("--- full register dump ---");
                for i in 0..16 { println!("  r{:2} = {:08x}", i, m.cpu.r[i]); }
                let r2 = m.cpu.r[2]; let r4 = m.cpu.r[4]; let r5 = m.cpu.r[5]; let r7 = m.cpu.r[7];
                println!("  poll addr r2={:08x} -> [r2]={:04x}", r2, m.bus.read16(r2, 0, false));
                println!("  r4={:08x} -> [r4]={:08x}", r4, m.bus.read32(r4, 0, false));
                println!("  r5={:08x} -> [r5]={:04x}", r5, m.bus.read16(r5, 0, false));
                println!("  r7 mask={:08x}", r7);
                // common candidate regs
                for (nm, a) in [("DISPSTAT",0x04000004u32),("IF",0x04000202),("IE",0x04000200),("IME",0x04000208),("VCOUNT",0x04000006)] {
                    println!("  {} {:08x} = {:04x}", nm, a, m.bus.read16(a, 0, false));
                }
                println!("=== dumping next 600 instruction PCs (loop detect) ===");
                let mut pc_counts: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
                let mut i = 0u32;
                let mut last_pcs: Vec<u32> = Vec::new();
                while i < 600 {
                    let pc = m.cpu.r[15].wrapping_sub(8); // instruction about to run (approx)
                    *pc_counts.entry(pc).or_insert(0) += 1;
                    last_pcs.push(pc);
                    let cost = m.cpu.step(&mut m.bus);
                    if cost == 0 { break; }
                    m.ppu.step(&mut m.bus, cost);
                    m.bus.step_timers(cost);
                    i += 1;
                }
                // print the most common PCs (the loop body)
                let mut v: Vec<(u32, u32)> = pc_counts.into_iter().collect();
                v.sort_by(|a, b| b.1.cmp(&a.1));
                println!("--- top PCs by hit count (loop body) ---");
                for (pc, n) in v.iter().take(12) {
                    let hw = m.bus.read16(*pc, 0, false);
                    println!("  {:08x} x{:4}  {:04x}  {}", pc, n, hw, thumb_disasm(*pc, hw as u32, 0));
                }
                break;
            }
        }
    }
}
