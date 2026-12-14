//! Windowed instruction trace (pc, raw, r0-r15, cpsr) around the A2 open of
//! the BitUnPack detail, to see exactly what the header vs row code loads.
use gba_core::machine::{Machine, SavOpts};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};

const SUMMARY: u32 = 0x0202_6800;
const UI_MAGIC: u32 = 0x4B4F_4955;
const FRAME: u64 = 280_896;
const KEY_A: u16 = 0x0001;
const KEY_DOWN: u16 = 0x0080;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut det_val: u32 = u32::MAX; // if given, write det_test=VAL before re-render
    let mut i = 1;
    while i < a.len() {
        if a[i] == "--det" && i + 1 < a.len() { det_val = a[i + 1].parse().unwrap(); i += 2; } else { i += 1; }
    }
    let mut m = Machine::new();
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot("/workspace/uploads/ecac6cb4adcc-test_rom.gba", &sav), "boot");
    let mut cyc = 0u64;
    let mut magic = 0u32;
    for _ in 0..3000 {
        magic = m.bus.read32(SUMMARY, 0x0800_0000, false);
        if magic == UI_MAGIC { break; }
        cyc += FRAME; m.run_to_cycle(cyc, 0);
    }
    assert_eq!(magic, UI_MAGIC);
    cyc += 30 * FRAME; m.run_to_cycle(cyc, 0);
    for _ in 0..9 {
        m.bus.set_key(KEY_DOWN, true); cyc += 5 * FRAME; m.run_to_cycle(cyc, 0);
        m.bus.set_key(KEY_DOWN, false); cyc += 5 * FRAME; m.run_to_cycle(cyc, 0);
    }
    // open window + attach trace sink
    let window = Arc::new(AtomicBool::new(true));
    let buf = Arc::new(Mutex::new(String::new()));
    {
        let w = window.clone();
        let b = buf.clone();
        m.cpu.trace_instr = Some(Box::new(move |pc: u32, raw: u32, r: &[u32; 16], cpsr: u32| {
            if !w.load(Ordering::Relaxed) { return; }
            let mut line = format!("{pc:08X} {raw:08X} {cpsr:08X}");
            for v in r { line += &format!(" {v:08X}"); }
            b.lock().unwrap().push_str(&line);
            b.lock().unwrap().push('\n');
        }));
    }
    // A tap -> renderDetail on the first press frame
    m.bus.set_key(KEY_A, true); cyc += 5 * FRAME; m.run_to_cycle(cyc, 0);
    m.bus.set_key(KEY_A, false); cyc += 5 * FRAME; m.run_to_cycle(cyc, 0);
    if det_val != u32::MAX {
        m.bus.write32(0x0200_A818, det_val, 0x0200_0000);
        m.bus.set_key(KEY_A, true); cyc += 8 * FRAME; m.run_to_cycle(cyc, 0);
        m.bus.set_key(KEY_A, false); cyc += 2 * FRAME; m.run_to_cycle(cyc, 0);
    }
    window.store(false, Ordering::Relaxed);
    let text = buf.lock().unwrap().clone();
    std::fs::write("/workspace/.tmp/trace_a2.log", &text).unwrap();
    println!("trace lines: {}", text.lines().count());
}
