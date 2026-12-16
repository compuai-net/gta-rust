//! Trace-contract tests (Phase 3.3 gate: Instr+Cycle == C++ goldens).
//!
//! Reproduces the C++ driver flow (gba.cpp: TraceSink, MMIO classification,
//! the scripted EWRAM self-test, the frame budget) in Rust and compares the
//! output byte-exactly against the C++-recorded goldens below.
//!
//! ```text
//! dummy_trace.log         MEM/MMIO golden: header + the 4 self-test accesses.
//!                         dummy.gba's 10-frame run touches no bus memory
//!                         (instruction fetches are trace-bypassed).
//! dummy_instr_prefix.txt  header + the first 1023 instruction lines. The
//!                         full run is 1,404,482 instructions (recorded from
//!                         GBA_TRACE_INSTR=... gba_cli --frames 10 --dump-ewram).
//! ```
//!
//! The formatter quirks (unpadded hex; r10..r15 printing as ra..rf because
//! std::hex is still active; thumb hardcoded false by the C++ callback) are
//! reproduced 1:1 in gba_core::trace.

use gba_core::machine::{Machine, SavOpts};
use gba_core::trace::{self, TraceInfo};
use std::cell::RefCell;
use std::rc::Rc;

const ROM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/data/dummy.gba");
const FRAMES: u32 = 10;
const BUDGET: u64 = 10 * 280_896; // 10 * Ppu::kFrameCycles
const TOTAL_INSTR: u64 = 1_404_482; // recorded from the C++ run
const PREFIX_LINES: usize = 1023; // I-lines after the header in the golden

fn golden(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("golden")
        .join(name);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("golden {} missing: {e}", path.display()));
    // EOL-normalised: goldens are committed LF-only, but a checkout with
    // core.autocrlf=true may hand us CRLF; compare logical line content.
    text.replace("\r\n", "\n")
}

/// Reproduces the gba.cpp trace plumbing: header + MEM/MMIO classification
/// + the scripted EWRAM self-test, then the frame budget.
#[test]
fn mem_mmio_trace_matches_golden() {
    let mut m = Machine::new();
    assert!(m.boot(ROM, &SavOpts::default()));

    let info = TraceInfo {
        rom_name: "dummy.gba".to_string(),
        frames: FRAMES,
    };
    let mut out = String::new();
    out.push_str(&trace::fmt_header(&info));

    // C++ gba.cpp: mmio = (a >= 0x04000000 && a < 0x04000400). The trace
    // fn is 'static, so the collector lives behind an Rc<RefCell<>>.
    let lines = Rc::new(RefCell::new(String::new()));
    let lines_c = Rc::clone(&lines);
    m.bus.set_mem_trace(move |t| {
        lines_c.borrow_mut().push_str(&trace::fmt_mem(
            trace::classify_mem(t.addr),
            t.is_write,
            t.addr,
            t.size,
            t.val,
            t.pc,
        ));
    });

    // Scripted Bus self-test (C++ gba.cpp dumpEwram block; reads use the
    // C++ default trace=true, pc=0).
    m.bus.write32(0x0200_0000, 0xDEAD_BEEF, 0);
    let got = m.bus.read32(0x0200_0000, 0, true);
    m.bus.write32(0x0200_0004, 0x1234_5678, 0);
    let got2 = m.bus.read32(0x0200_0004, 0, true);
    assert_eq!(got, 0xDEAD_BEEF);
    assert_eq!(got2, 0x1234_5678);

    m.run_to_cycle(BUDGET, 0);
    assert_eq!(m.cpu.cycles, BUDGET);
    out.push_str(&lines.borrow());

    assert_eq!(
        out,
        golden("dummy_trace.log").as_str(),
        "MEM/MMIO trace must be byte-identical to the C++ golden (EOL-normalised)"
    );
}

/// Instruction-trace parity: prefix bytes + total instruction count.
#[test]
fn instr_trace_prefix_matches_golden() {
    let mut m = Machine::new();
    assert!(m.boot(ROM, &SavOpts::default()));

    // C++ instrTraceCb hardcodes thumb=false -- reproduced faithfully.
    // 'static hook -> shared collector behind Rc<RefCell<>>.
    let prefix = Rc::new(RefCell::new(String::new()));
    let total = Rc::new(RefCell::new(0u64));
    let p_c = Rc::clone(&prefix);
    let t_c = Rc::clone(&total);
    m.cpu.trace_instr = Some(Box::new(
        move |pc: u32, _raw: u32, r: &[u32; 16], cpsr: u32| {
            *t_c.borrow_mut() += 1;
            if *t_c.borrow() <= PREFIX_LINES as u64 {
                p_c.borrow_mut()
                    .push_str(&trace::fmt_instr(pc, false, cpsr, r));
            }
        },
    ));

    m.run_to_cycle(BUDGET, 0);
    assert_eq!(m.cpu.cycles, BUDGET);
    assert_eq!(
        *total.borrow(),
        TOTAL_INSTR,
        "instruction count over 10 frames must match the C++ run"
    );
    let prefix = prefix.borrow().clone();

    let g = golden("dummy_instr_prefix.txt");
    let mut g_lines = g.lines();
    // Header line.
    assert_eq!(
        g_lines.next().unwrap(),
        trace::fmt_header(&TraceInfo {
            rom_name: "dummy.gba".to_string(),
            frames: FRAMES
        })
        .trim_end_matches('\n'),
        "golden header mismatch"
    );
    // First 1023 instruction lines, byte-exact.
    let prefix_expected: String = g_lines.map(|l| format!("{l}\n")).collect();
    assert_eq!(
        prefix, prefix_expected,
        "instruction-trace prefix must be byte-identical to the C++ golden"
    );
}

#[test]
fn trace_kind_classification_boundaries() {
    // C++ gba.cpp: (a >= 0x04000000 && a < 0x04000400) ? MMIO : MEM.
    assert_eq!(trace::classify_mem(0x03FF_FFFF), trace::MemKind::Mem);
    assert_eq!(trace::classify_mem(0x0400_0000), trace::MemKind::Mmio);
    assert_eq!(trace::classify_mem(0x0400_03FF), trace::MemKind::Mmio);
    assert_eq!(trace::classify_mem(0x0400_0400), trace::MemKind::Mem);
    assert_eq!(trace::classify_mem(0x0200_0000), trace::MemKind::Mem);
}

#[test]
fn mem_trace_sees_reads_and_writes_with_pc() {
    // Sanity: the Bus trace fires for traced reads and all writes with the
    // right size/pc attribution (C++ MemTraceFn arguments).
    let mut m = Machine::new();
    assert!(m.boot(ROM, &SavOpts::default()));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let seen_c = Rc::clone(&seen);
    m.bus.set_mem_trace(move |t| seen_c.borrow_mut().push(*t));
    m.bus.write16(0x0200_1000, 0xABCD, 0x0800_0000);
    let v = m.bus.read16(0x0200_1000, 0x0800_0000, true);
    assert_eq!(v, 0xABCD);
    m.bus.read16(0x0200_1000, 0x0800_0000, false); // untraced read: no line
    let seen = seen.borrow();
    assert_eq!(seen.len(), 2, "write + traced read only");
    assert!(seen[0].is_write && seen[0].size == 2 && seen[0].pc == 0x0800_0000);
    assert!(!seen[1].is_write && seen[1].val == 0xABCD);
}
