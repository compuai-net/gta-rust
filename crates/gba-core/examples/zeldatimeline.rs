//! zeldatimeline â€” phase-map probe: per-window pc histogram + park/SWI/DISPCNT state.
//! usage: zeldatimeline <rom> [total_steps] [window_steps]
use gba_core::machine::{Machine, SavOpts};
use std::collections::HashMap;

fn real_main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = args
        .get(1)
        .cloned()
        .expect("usage: zeldatimeline <rom> [total_steps] [window_steps]");
    let total: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(3_000_000);
    let window: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(100_000);

    let mut m = Machine::new();
    if !m.boot(&rom, &SavOpts {
        path: "/dev/null".into(),
        ..Default::default()
    }) {
        eprintln!("zeldatimeline: boot() failed");
        std::process::exit(1);
    }

    // SWI counter via the pre-exec trace hook (fires on every real fetch).
    let swi_all = std::rc::Rc::new(std::cell::RefCell::new(HashMap::new()));
    {
        let s = std::rc::Rc::clone(&swi_all);
        m.cpu.trace_instr = Some(Box::new(move |_pc, raw, _r, _cpsr| {
            let n = if (raw >> 24) == 0x0F {
                (raw & 0xFF) as u16
            } else if (raw & 0xFF00) == 0xDF00 {
                (raw & 0xFF) as u16
            } else {
                return;
            };
            *s.borrow_mut().entry(n).or_insert(0) += 1;
        }));
    }

    let mut pc_hist: HashMap<u32, u64> = HashMap::new();
    let mut parked = 0u64;
    let mut total_cycles = 0u64;
    let mut swi_prev: HashMap<u16, u64> = HashMap::new();
    let mut lcd_on_at: Option<u64> = None;
    let mut step = 0u64;

    while step < total {
        // pc about to execute (stale shim pc while parked -> shows as 0x08)
        let pc = m.cpu.r[15].wrapping_sub(8);
        let cost = m.cpu.step(&mut m.bus);
        m.ppu.step(&mut m.bus, cost);
        m.bus.step_timers(cost);
        step += 1;
        total_cycles += cost as u64;
        if cost == 1232 {
            parked += 1;
        }
        *pc_hist.entry(pc).or_insert(0) += 1;

        if step % window == 0 {
            let dispcnt = m.bus.read16(0x0400_0000, pc, false);
            let ie = m.bus.read16(0x0400_0200, pc, false);
            let iflg = m.bus.read16(0x0400_0202, pc, false);
            let ime = (m.bus.read16(0x0400_0208, pc, false) & 1) != 0;
            if dispcnt & 0x80 != 0 && lcd_on_at.is_none() {
                lcd_on_at = Some(total_cycles);
            }
            let mut v: Vec<(u32, u64)> = pc_hist.drain().collect();
            v.sort_by_key(|b| std::cmp::Reverse(b.1));
            let top: Vec<String> = v
                .iter()
                .take(5)
                .map(|(a, c)| format!("{:08x}x{}", a, c))
                .collect();
            let swi_delta: Vec<String> = {
                let snap = swi_all.borrow();
                let mut d: Vec<(u16, u64)> = Vec::new();
                for (k, v) in snap.iter() {
                    let p = swi_prev.get(k).copied().unwrap_or(0);
                    if *v > p {
                        d.push((*k, v - p));
                    }
                }
                d.sort_by_key(|b| std::cmp::Reverse(b.1));
                let out: Vec<String> = d
                    .iter()
                    .take(4)
                    .map(|(k, c)| format!("#{k}x{c}"))
                    .collect();
                swi_prev = snap.clone();
                out
            };
            println!(
                "W{:03} step={:>9} cyc={:>10} parked={:>6} dispcnt=0x{:04x}{} ie=0x{:02x} if=0x{:02x} ime={} | swi: {} | top: {}",
                step / window,
                step,
                total_cycles,
                parked,
                dispcnt,
                if dispcnt & 0x80 != 0 { " LCD-ON" } else { "" },
                ie,
                iflg,
                ime,
                swi_delta.join(" "),
                top.join(" ")
            );
            parked = 0;
        }
    }

    let mut sv: Vec<(u16, u64)> = swi_all.borrow_mut().drain().collect();
    sv.sort_by_key(|b| std::cmp::Reverse(b.1));
    println!(
        "FINAL steps={} cycles={} lcd_on_at={:?} swis={:?}",
        step,
        total_cycles,
        lcd_on_at,
        &sv[..sv.len().min(10)]
    );

}
fn main() {
    let child = std::thread::Builder::new().stack_size(256 * 1024 * 1024).spawn(real_main).expect("spawn big-stack thread");
    match child.join() { Ok(()) => {} Err(_) => std::process::exit(101) }
}
