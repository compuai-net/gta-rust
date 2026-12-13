//! zeldahunt — catch the first instruction that sends the CPU into the
//! unmapped region (pc >= 0x0E000000). Dumps the last 64 instructions +
//! registers so the offending branch (POP{PC}/BX/BLX/...) is visible.
//! usage: zeldahunt <rom> [start_cycle] [max_steps]
use gba_core::disasm::{arm_disasm, thumb_disasm};
use gba_core::machine::{Machine, SavOpts};
use std::collections::VecDeque;

struct Rec {
    pc: u32,
    w: u32,
    w2: u32,
    thumb: bool,
    dis: String,
    sp: u32,
    lr: u32,
    r: [u32; 16],
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = args
        .get(1)
        .cloned()
        .expect("usage: zeldahunt <rom> [start_cycle] [max_steps]");
    let start: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(61_900_000);
    let max_steps: u64 = args
        .get(3)
        .and_then(|s| s.parse().ok())
        .unwrap_or(400_000);

    let mut m = Machine::new();
    if !m.boot(&rom, &SavOpts {
        path: "/dev/null".into(),
        ..Default::default()
    }) {
        eprintln!("zeldahunt: boot() failed");
        std::process::exit(1);
    }
    if start > 0 {
        m.run_to_cycle(start, 0);
    }

    let mut ring: VecDeque<Rec> = VecDeque::new();
    let ring_sz = 64usize;
    let mut steps = 0u64;
    let mut cycles = 0u64;
    while steps < max_steps {
        let pc = m.cpu.r[15].wrapping_sub(8);
        let thumb = m.cpu.thumb;
        let (w, w2, dis) = if thumb {
            let hw = u32::from(m.bus.read16(pc, pc, false));
            let is32 = matches!(hw >> 11, 0b11101u32 | 0b11110u32 | 0b11111u32);
            let hw2 = if is32 { u32::from(m.bus.read16(pc + 2, pc, false)) } else { 0 };
            (hw, hw2, thumb_disasm(pc, hw, hw2))
        } else {
            let wd = m.bus.read32(pc, pc, false);
            (wd, 0, arm_disasm(pc, wd))
        };
        let rec = Rec {
            pc,
            w,
            w2,
            thumb,
            dis,
            sp: m.cpu.r[13],
            lr: m.cpu.r[14],
            r: m.cpu.r,
        };
        ring.push_back(rec);
        if ring.len() > ring_sz {
            ring.pop_front();
        }

        let cost = m.cpu.step(&mut m.bus);
        m.ppu.step(&mut m.bus, cost);
        m.bus.step_timers(cost);
        steps += 1;
        cycles += cost as u64;

        let npc = m.cpu.r[15].wrapping_sub(8);
        if npc >= 0x0E000000 {
            let last = ring.back().expect("ring");
            println!(
                "INSANE at step={} cycle~{} : last-sane-pc={:08x} -> npc={:08x}",
                steps, cycles, last.pc, npc
            );
            println!(
                "regs AFTER jump: r0={:08x} r1={:08x} r2={:08x} r3={:08x} sp={:08x} lr={:08x} pc(next)={:08x} thumb={}",
                m.cpu.r[0], m.cpu.r[1], m.cpu.r[2], m.cpu.r[3],
                m.cpu.r[13], m.cpu.r[14], npc, m.cpu.thumb
            );
            println!("--- last {} instructions before the jump ---", ring.len());
            for rec in ring.iter() {
                println!(
                    "  {:08x} {} {:08x}{:<8} {:<44} sp={:08x} lr={:08x}",
                    rec.pc,
                    if rec.thumb { "T" } else { "A" },
                    rec.w,
                    if rec.w2 != 0 { format!("{:08x}", rec.w2) } else { String::new() },
                    rec.dis,
                    rec.sp,
                    rec.lr
                );
            }
            break;
        }
    }
    if steps >= max_steps {
        println!(
            "no insane pc within {} steps (last pc={:08x})",
            max_steps,
            m.cpu.r[15].wrapping_sub(8)
        );
    }
}
