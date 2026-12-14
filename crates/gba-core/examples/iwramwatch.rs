//! iwramwatch -- write-attribution probe for the Crash Bandicoot (ACQP) overlay.
//!
//! Logs every write into IWRAM 0x030017a0..0x030018e0 (overlay: routine A +
//! data block + the tail-jump target region around 0x030018b4), attributing
//! each to CPU (pc + disasm) or a DMA channel (cnt_l delta + dad). Also logs
//! every CpuSet/CpuFastSet (0x0B/0x0C) and decompression SWI (0x0B..=0x18)
//! call with its arguments.
//!
//! Snapshot reads go through bus.read32 (uniform dma_drain side effects on
//! every step, so phase attribution stays valid).
//!
//! usage: iwramwatch <rom> [max_steps]
use gba_core::machine::{Machine, SavOpts};
use gba_core::disasm::{arm_disasm, thumb_disasm};

const LO: u32 = 0x0300_17a0;
const HI: u32 = 0x0300_18e0;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = args.get(1).cloned().expect("usage: iwramwatch <rom> [max_steps]");
    let max_steps: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(300_000);
    let mut m = Machine::new();
    if !m.boot(&rom, &SavOpts { path: "/dev/null".into(), ..Default::default() }) {
        eprintln!("iwramwatch: boot() failed for {}", rom);
        std::process::exit(1);
    }
    let addrs: Vec<u32> = (LO..HI).step_by(4).collect();
    let n = addrs.len();
    let mut snap = vec![0u32; n];
    for (i, a) in addrs.iter().enumerate() { snap[i] = m.bus.read32(*a, *a, false); }

    let mut logged = 0usize;
    let mut cpu_writes = 0usize;
    let mut dev_writes = 0usize;

    for step in 0..max_steps {
        let thumb = m.cpu.thumb;
        let addr = m.cpu.r[15].wrapping_sub(8);
        let (raw, dis) = if thumb {
            let hw = m.bus.read16(addr, addr, false) as u32;
            let hw2 = if (hw >> 11) == 0x1E { m.bus.read16(addr.wrapping_add(2), addr, false) as u32 } else { 0 };
            (hw, thumb_disasm(addr, hw, hw2))
        } else {
            let w = m.bus.read32(addr, addr, false);
            (w, arm_disasm(addr, w))
        };

        // Log memory/decompression SWI calls.
        let is_swi = if thumb { (raw & 0xFF00) == 0xDF00 } else { (raw & 0x0F000000) == 0x0B000000 };
        if is_swi {
            let num = if thumb { (raw & 0xFF) as u8 } else { ((raw >> 16) & 0xFF) as u8 };
            if (0x0B..=0x18).contains(&num) {
                println!("[SWI {:02X}] step {:>7} cyc {:>9} pc {:08x}{} src={:08x} dst={:08x} mode={:08x}",
                    num, step, m.cpu.cycles, addr, if thumb {"T"} else {"A"},
                    m.cpu.r[0], m.cpu.r[1], m.cpu.r[2]);
            }
        }

        let cost = m.cpu.step(&mut m.bus);

        // ---- phase 1 diff: CPU writes ----
        for (i, a) in addrs.iter().enumerate() {
            let cur = m.bus.read32(*a, *a, false);
            if cur != snap[i] {
                cpu_writes += 1;
                if logged < 4000 {
                    println!("  W-CPU step {:>7} cyc {:>9} {:08x}: {:08x} -> {:08x} | pc {:08x}{} raw {:08x} {}",
                        step, m.cpu.cycles, a, snap[i], cur, addr, if thumb {"T"} else {"A"}, raw, dis);
                }
                logged += 1;
                snap[i] = cur;
            }
        }

        // ---- phase 2: PPU + timers/DMA ----
        let mut prev_cnt = [0u16; 4];
        let mut prev_dad = [0u32; 4];
        for c in 0..4 { let ch = &m.bus.dma().ch[c]; prev_cnt[c] = ch.cnt_l; prev_dad[c] = ch.dad; }
        m.ppu.step(&mut m.bus, cost);
        m.bus.step_timers(cost);
        let mut active: Vec<(usize, u32, u16, u16)> = Vec::new();
        for c in 0..4 {
            let (dad, cnt) = { let ch = &m.bus.dma().ch[c]; (ch.dad, ch.cnt_l) };
            if cnt != prev_cnt[c] || dad != prev_dad[c] { active.push((c, dad, prev_cnt[c], cnt)); }
        }
        for (i, a) in addrs.iter().enumerate() {
            let cur = m.bus.read32(*a, *a, false);
            if cur != snap[i] {
                dev_writes += 1;
                if logged < 4000 {
                    let attr: Vec<String> = active.iter().map(|(c, d, p, q)| format!("dma{} dad={:08x} cnt {}->{}", c, d, p, q)).collect();
                    println!("  W-DEV step {:>7} cyc {:>9} {:08x}: {:08x} -> {:08x} | {}",
                        step, m.cpu.cycles, a, snap[i], cur, attr.join("; "));
                }
                logged += 1;
                snap[i] = cur;
            }
        }

        // Runaway guard: the fatal tail-jump lands ~step 291297; stop shortly after.
        if step == max_steps.saturating_sub(1) { break; }
    }

    println!("\n--- summary: {} CPU writes, {} DEV writes, {} logged ---", cpu_writes, dev_writes, logged);
    println!("--- final region contents ---");
    for a in addrs {
        let w = m.bus.read32(a, a, false);
        println!("  {:08x}: {:08x}", a, w);
    }
}
