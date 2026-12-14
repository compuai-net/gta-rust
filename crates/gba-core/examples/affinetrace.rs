//! Windowed instruction trace (pc, raw, cpsr, r0-r15) around the first
//! ObjAffineSet SWI call (site pc=0x08001B10, raw=0xEF0F0000), under --bios.
use gba_core::machine::{Machine, SavOpts};
use std::sync::{Arc, Mutex, atomic::{AtomicU32, Ordering}};

const FRAME: u64 = 280_896;
const SITE: u32 = 0x0800_1B10;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let rom = a.get(1).cloned().expect("usage: affinetrace <rom> <bios> [out]");
    let bios = a.get(2).cloned().expect("usage: affinetrace <rom> <bios> [out]");
    let out = a.get(3).cloned().unwrap_or("/workspace/.tmp/affine_trace.log".into());

    let mut m = Machine::new();
    assert!(m.load_bios(&bios), "load_bios {bios}");
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot(&rom, &sav), "boot {rom}");

    let mode = Arc::new(AtomicU32::new(0)); // 0 idle, 1 capturing, 2 done
    let count = Arc::new(AtomicU32::new(0));
    let buf = Arc::new(Mutex::new(String::new()));
    {
        let (mode, count, buf) = (mode.clone(), count.clone(), buf.clone());
        m.cpu.trace_instr = Some(Box::new(move |pc: u32, raw: u32, r: &[u32; 16], cpsr: u32| {
            let s = mode.load(Ordering::Relaxed);
            if s == 0 {
                if pc == SITE || ((raw & 0x00FF_FFFF) == 0x000F_0000 && (pc & 0xF000_0000) == 0x0800_0000) {
                    mode.store(1, Ordering::Relaxed);
                    count.store(0, Ordering::Relaxed);
                } else {
                    return;
                }
            }
            let c = count.fetch_add(1, Ordering::Relaxed);
            if c >= 400 {
                mode.store(2, Ordering::Relaxed);
                return;
            }
            let mut line = format!("{pc:08X} {raw:08X} {cpsr:08X}");
            for v in r { line += &format!(" {v:08X}"); }
            let mut b = buf.lock().unwrap();
            b.push_str(&line);
            b.push('\n');
        }));
    }

    let mut frames = 0u64;
    for f in 1..=400u64 {
        m.run_to_cycle(f * FRAME, 0);
        frames = f;
        if mode.load(Ordering::Relaxed) >= 2 { break; }
    }
    let text = buf.lock().unwrap().clone();
    std::fs::write(&out, &text).unwrap();
    println!("frames={frames} mode={} lines={} -> {out}", mode.load(Ordering::Relaxed), text.lines().count());
}
