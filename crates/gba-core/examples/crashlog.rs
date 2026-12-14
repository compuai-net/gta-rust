//! crashlog -- freeze/crash logger for Crash Bandicoot XS (ACQP), BIOS-less.
//!
//! Runs the machine frame-by-frame, hashes the framebuffer each frame. When
//! the hash stays identical for `--thresh` frames (freeze detected) OR the
//! machine panics, a detailed log is written to `--log`:
//!   - frame timeline + freeze point
//!   - full CPU state (pc, cpsr/IME, r0-r15)
//!   - MMIO census: IE/IF/POSTFLAG, DISPCNT/VCOUNT, all 4 DMA channels, TM0-3
//!   - SWI work area (IWRAM 0x03007F80+) + stack window hex dumps
//!   - instruction ring (last N instrs, disassembled) + PC census
//!   - SWI histogram over the ring
//! Ground truth context: mGBA boots crash.gba to the language-select menu;
//! gta-rust --bios (emibios) runs the intro past the copyright screen;
//! gta-rust BIOS-less freezes on the copyright screen. The dump itself is
//! fine -- the defect is in the BIOS-less SWI/IRQ bridge.
//!
//! usage: crashlog <rom> [--frames N] [--thresh N] [--ring N] [--log PATH]
use gba_core::machine::{Machine, SavOpts};
use gba_core::disasm::{arm_disasm, thumb_disasm};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt::Write as _;
use std::rc::Rc;
use std::cell::RefCell;

const RING_CAP: usize = 32_768;

fn fb_hash(fb: &[u32; 240 * 160]) -> u64 {
    // FNV-1a over every word: cheap + exact enough for stillness detection.
    let mut h: u64 = 0xcbf29ce484222325;
    for w in fb.iter() {
        h ^= (*w as u64) & 0xFF;
        h = h.wrapping_mul(0x100000001b3);
        h ^= ((*w as u64) >> 8) & 0xFF;
        h = h.wrapping_mul(0x100000001b3);
        h ^= ((*w as u64) >> 16) & 0xFF;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn hexdump(out: &mut String, title: &str, m: &mut Machine, base: u32, len: u32) {
    writeln!(out, "\n--- {} [{:08x}..{:08x}] ---", title, base, base.wrapping_add(len)).unwrap();
    for off in (0..len).step_by(16) {
        let a = base.wrapping_add(off);
        let mut bytes = [0u8; 16];
        for i in 0..16usize {
            bytes[i] = if off + (i as u32) < len {
                m.bus.read8(a.wrapping_add(i as u32), 0, false)
            } else { 0 };
        }
        let hexs: Vec<String> = bytes.iter().map(|b| format!("{:02x}", b)).collect();
        writeln!(out, "  {:08x}: {}", a, hexs.join(" ")).unwrap();
    }
}

fn dump_mmio(out: &mut String, m: &mut Machine) {
    let ie = m.bus.read16(0x0400_0200, 0, false);
    let dispstat = m.bus.read16(0x0400_0004, 0, false);
    let dispcnt = m.bus.read16(0x0400_0000, 0, false);
    let vcount = m.bus.read16(0x0400_0006, 0, false);
    let iflag = m.bus.read16(0x0400_0202, 0, false);
    let post = m.bus.read8(0x0400_0300, 0, false);
    writeln!(out, "DISPCNT={:04x} (LCD {})  DISPSTAT={:04x} (VBlank {} HBlank {} VIRQ {})  VCOUNT={}",
        dispcnt, if dispcnt & 0x80 != 0 {"ON"} else {"OFF"},
        dispstat,
        if dispstat & 1 != 0 {"y"} else {"n"},
        if dispstat & 2 != 0 {"y"} else {"n"},
        if dispstat & 8 != 0 {"y"} else {"n"}, vcount).unwrap();
    writeln!(out, "IE={:04x}  IF={:04x}  POSTFLAG={:02x}  IME(cpsr bit7)={}",
        ie, iflag, post, (m.cpu.cpsr >> 7) & 1).unwrap();
    // DMA 0..3: SAR32 DAD32 CNT_L16 CNT_L_hi8 CNT_H16 CNT_H_hi8 (12 bytes ea)
    for ch in 0..4 {
        let base = 0x0400_00B0 + ch * 12;
        let sar = m.bus.read32(base, 0, false);
        let dad = m.bus.read32(base + 4, 0, false);
        let cl = m.bus.read16(base + 8, 0, false);
        let chi = m.bus.read16(base + 10, 0, false);
        writeln!(out, "DMA{}: SAR={:08x} DAD={:08x} CNT_LO={:04x} CNT_HI={:04x} {}",
            ch, sar, dad, cl, chi,
            if chi & 0x8000 != 0 {"[busy/enable]"} else {"[idle]"}).unwrap();
    }
    // Timers 0..3: DATA16 TM16 LOAD16 CNT16 at 0x04000100 + ch*8
    for ch in 0..4 {
        let base = 0x0400_0100 + ch * 8;
        let data = m.bus.read16(base, 0, false);
        let tm = m.bus.read16(base + 2, 0, false);
        let load = m.bus.read16(base + 4, 0, false);
        let cnt = m.bus.read16(base + 6, 0, false);
        writeln!(out, "TM{}: DATA={:04x} CTRL={:04x} LOAD={:04x} CNT={:04x}", ch, data, tm, load, cnt).unwrap();
    }
}

fn main() {
    // Panic hook: a real panic ("crash") gets logged with state too.
    let panic_log = std::env::var("CRASHLOG_PANIC").unwrap_or_else(|_| "/workspace/crash_panic.log".into());
    std::panic::set_hook(Box::new(move |info| {
        let _ = std::fs::write(&panic_log, format!("PANIC at {:?}\n{}\n", std::time::SystemTime::now(), info));
    }));

    let args: Vec<String> = std::env::args().collect();
    let rom = args.get(1).cloned().expect("usage: crashlog <rom> [--frames N] [--thresh N] [--ring N] [--log PATH]");
    let mut max_frames: u32 = 900;
    let mut thresh: u32 = 60;      // frames with identical fb hash => freeze
    let mut ring_n: usize = 1024;  // disassembled tail of the instruction ring
    let mut log_path = "/workspace/crash_freeze.log".to_string();
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--frames" => { max_frames = args.get(i+1).and_then(|s| s.parse().ok()).unwrap_or(max_frames); i += 2; }
            "--thresh" => { thresh = args.get(i+1).and_then(|s| s.parse().ok()).unwrap_or(thresh); i += 2; }
            "--ring" => { ring_n = args.get(i+1).and_then(|s| s.parse().ok()).unwrap_or(ring_n); i += 2; }
            "--log" => { log_path = args.get(i+1).cloned().unwrap_or(log_path); i += 2; }
            _ => i += 1,
        }
    }

    // Instruction ring: (addr, word, sp). Shared with the trace hook.
    let ring: Rc<RefCell<VecDeque<(u32, u32, u32)>>> = Rc::new(RefCell::new(VecDeque::new()));
    let ring_hook = ring.clone();

    let mut m = Machine::new();
    if !m.boot(&rom, &SavOpts { path: "/dev/null".into(), ..Default::default() }) {
        eprintln!("crashlog: boot() failed for {}", rom);
        std::process::exit(1);
    }
    // BIOS-less path: no load_bios() -- that IS the path under investigation.
    m.cpu.trace_instr = Some(Box::new(move |addr: u32, w: u32, regs: &[u32; 16], _cpsr: u32| {
        let mut q = ring_hook.borrow_mut();
        q.push_back((addr, w, regs[13]));
        if q.len() > RING_CAP { q.pop_front(); }
    }));

    let mut timeline: Vec<(u32, u64)> = Vec::new();
    let mut last_hash = fb_hash(m.fb());
    let mut stable_run: u32 = 0;
    let mut freeze_frame: Option<u32> = None;
    let mut panic_hit: Option<String> = None;

    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for f in 1..=max_frames {
            m.run_frame();
            let h = fb_hash(m.fb());
            timeline.push((f, h));
            if h == last_hash { stable_run += 1; } else { stable_run = 0; last_hash = h; }
            if stable_run >= thresh && freeze_frame.is_none() {
                freeze_frame = Some(f);
            }
            if freeze_frame.is_some() && f >= freeze_frame.unwrap() + 8 { break; }
        }
    }));
    if res.is_err() {
        panic_hit = Some("frame loop panicked (see /workspace/crash_panic.log)".into());
    }

    // Post-freeze instruction census window: ~1 frame of steps.
    for _ in 0..280_896 / 4 {
        let cost = m.cpu.step(&mut m.bus);
        if cost == 0 { break; }
        m.ppu.step(&mut m.bus, cost);
        m.bus.step_timers(cost);
    }

    // ---------------- build the log ----------------
    let mut out = String::new();
    let _ = writeln!(out, "=== crashlog: BIOS-less freeze/crash report ===");
    let _ = writeln!(out, "rom: {}", rom);
    let _ = writeln!(out, "path: BIOS-less (no retail/emibios BIOS) -- the defective path");
    if let Some(ff) = freeze_frame {
        let _ = writeln!(out, "FREEZE DETECTED: framebuffer hash stable for {} frames at frame {} (cycles {})", thresh, ff, m.cpu.cycles);
    } else if panic_hit.is_some() {
        let _ = writeln!(out, "PANIC: {}", panic_hit.as_deref().unwrap());
    } else {
        let _ = writeln!(out, "no freeze detected within {} frames (stable-run {} < {})", max_frames, stable_run, thresh);
    }
    let _ = writeln!(out, "ground truth: mGBA boots this ROM to the language-select menu;");
    let _ = writeln!(out, "gta-rust --bios runs the intro (VV logo). ROM dump verified fine.");
    let _ = writeln!(out, "=> defect lives in the BIOS-less SWI/IRQ bridge, NOT the dump.");

    // Timeline transitions (hash changes only).
    let _ = writeln!(out, "\n--- frame timeline (transitions) ---");
    let mut prev = u64::MAX;
    for (f, h) in &timeline {
        if *h != prev {
            let _ = writeln!(out, "  frame {:>4}: fb hash {:016x}", f, h);
            prev = *h;
        }
    }

    let _ = writeln!(out, "\n--- CPU state ---");
    let pc = m.cpu.r[15].wrapping_sub(8);
    let _ = writeln!(out, "pc(fetch)={:08x}  r15={:08x}  thumb={}  cpsr={:08x}", pc, m.cpu.r[15], m.cpu.thumb, m.cpu.cpsr);
    for (i, v) in m.cpu.r.iter().enumerate() {
        let _ = writeln!(out, "  r{:>2} = {:08x}", i, v);
    }

    let _ = writeln!(out, "\n--- MMIO census ---");
    dump_mmio(&mut out, &mut m);

    hexdump(&mut out, "SWI/IWRAM work area", &mut m, 0x0300_7F80, 0x80);
    let sp = m.cpu.r[13];
    hexdump(&mut out, "stack window around SP", &mut m, sp.wrapping_sub(0x40), 0xC0);
    hexdump(&mut out, "code window around PC", &mut m, pc.wrapping_sub(0x20), 0x60);

    // Instruction ring: disassemble tail + PC census + SWI histogram.
    let q = ring.borrow();
    let _ = writeln!(out, "\n--- instruction ring: last {} of {} entries ---", ring_n, q.len());
    let tail: Vec<(u32, u32, u32)> = q.iter().skip(q.len().saturating_sub(ring_n)).cloned().collect();
    let mut census: HashMap<u32, u64> = HashMap::new();
    let mut swi_hist: BTreeMap<u32, u64> = BTreeMap::new();
    for (a, w, _sp) in &tail {
        *census.entry(*a).or_insert(0) += 1;
        let is_thumb = m.cpu.thumb;
        if is_thumb {
            let op11 = w >> 11;
            if op11 == 0x1B { *swi_hist.entry((w & 0xFF) as u32).or_insert(0) += 1; }
        } else if (w >> 24) == 0xFF && ((w >> 28) & 0xF) != 0xF {
            *swi_hist.entry((w >> 16) & 0xFF).or_insert(0) += 1;
        }
    }
    let _ = writeln!(out, "pc census (top 12 in tail):");
    let mut cv: Vec<(u32, u64)> = census.into_iter().collect();
    cv.sort_by(|a, b| b.1.cmp(&a.1));
    for (a, c) in cv.iter().take(12) {
        let _ = writeln!(out, "  {:08x}  {}x", a, c);
    }
    if !swi_hist.is_empty() {
        let _ = writeln!(out, "SWI histogram (tail):");
        for (n, c) in &swi_hist {
            let _ = writeln!(out, "  SWI #{:>3}: {}x", n, c);
        }
    } else {
        let _ = writeln!(out, "no SWI in the tail window");
    }
    let _ = writeln!(out, "\n--- tail disassembly ---");
    let is_thumb = m.cpu.thumb;
    for (a, w, sp) in &tail {
        let mark = if *a == pc { "  <== sticky PC" } else { "" };
        if is_thumb {
            let _ = writeln!(out, "  {:08x}: {:04x}  {}  (sp={:08x}){}", a, w, thumb_disasm(*a, *w, 0), sp, mark);
        } else {
            let _ = writeln!(out, "  {:08x}: {:08x}  {}  (sp={:08x}){}", a, w, arm_disasm(*a, *w), sp, mark);
        }
    }

    if let Err(e) = std::fs::write(&log_path, out) {
        eprintln!("crashlog: failed to write {}: {}", log_path, e);
        std::process::exit(1);
    }
    let ff = freeze_frame.map(|f| f.to_string()).unwrap_or_else(|| "-".into());
    println!("crashlog: freeze_frame={} log written to {}", ff, log_path);
}
