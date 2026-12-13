//! Phase-5 gate: savestate acceptance harness (Rust port of the C++
//! `tests/savestate_test.cpp`, 11 checks -- mirrored 1:1).
//!
//! Acceptance criteria (plan Step 12):
//!   1. Round-trip is byte-identical: run N frames -> save -> restore into a
//!      FRESH machine -> run N more frames -> the framebuffer (and the cycle
//!      count) must match an uninterrupted 2N-frame run exactly.
//!   2. A wrong-version / truncated / bad-magic file FAILS LOUDLY (load()
//!      returns Err with a message) -- never silently corrupts state.
//!
//! The machine setup + run loop use the `Machine` itself (boot + absolute
//! run_to_cycle budget -- the C++ CLI drive protocol, Phase-4 lesson).
//! scroll.gba is the C++ harness ROM.
//!
//! STACK NOTE: `Machine` is ~554 KB; the harness runs on a 64 MB-stack
//! thread (see cart_persistence.rs for the same pattern).

use gba_core::machine::{Machine, SavOpts};
use gba_core::ppu::K_FRAME_CYCLES;

const ROM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/data/scroll.gba");

struct Checks {
    n: u32,
    fails: u32,
}

impl Checks {
    fn new() -> Self {
        Checks { n: 0, fails: 0 }
    }
    fn check(&mut self, cond: bool, what: &str) {
        self.n += 1;
        if !cond {
            self.fails += 1;
            eprintln!("  FAIL: {}", what);
        }
    }
}

/// Compare two framebuffers; report up to 5 differing pixels.
fn fb_diff(a: &[u32], b: &[u32]) -> u32 {
    let mut diffs = 0u32;
    for i in 0..a.len().min(b.len()) {
        if a[i] != b[i] {
            if diffs < 5 {
                eprintln!("    fb[{}]: ref=0x{:08x} got=0x{:08x}", i, a[i], b[i]);
            }
            diffs += 1;
        }
    }
    diffs
}

fn boot() -> Machine {
    let mut m = Machine::new();
    assert!(m.boot(ROM, &SavOpts::default()), "scroll.gba must load");
    m
}

fn run_all() -> Result<(), String> {
    let mut ck = Checks::new();
    let frame = K_FRAME_CYCLES; // 280,896
    let s = 100 * frame; // save point
    let t = 200 * frame; // end point

    eprintln!("== savestate round-trip on scroll.gba ==");

    // --- reference: uninterrupted 200 frames -------------------------------
    let fb_ref;
    let ref_cycles;
    {
        let mut reference = boot();
        reference.run_to_cycle(t, 0);
        fb_ref = reference.fb().to_vec();
        ref_cycles = reference.cpu.cycles; // Machine keeps cpu pub (C++ reads cpu.cycles)
    }

    // --- interrupted: 100 frames -> save -> restore into a FRESH machine ---
    let blob;
    let fb_at_s;
    let save_cycles;
    {
        let mut a = boot();
        a.run_to_cycle(s, 0);
        fb_at_s = a.fb().to_vec();
        blob = a.save_state_blob();
        save_cycles = a.cpu.cycles;
    }
    eprintln!(
        "  state blob: {} bytes (saved at cycle {})",
        blob.len(),
        save_cycles
    );

    let fb_b;
    {
        let mut b = boot(); // fresh machine, same ROM, reset
        match b.load_state_blob(&blob) {
            Ok(()) => ck.check(true, "load(valid blob) succeeds"),
            Err(e) => {
                ck.check(false, "load(valid blob) succeeds");
                eprintln!("  (load error: {})", e);
            }
        }
        b.run_to_cycle(t, 0);
        fb_b = b.fb().to_vec();
        let b_cycles = b.cpu.cycles;

        // --- the round-trip must be byte-identical -----------------------------
        let d = fb_diff(&fb_ref, &fb_b);
        ck.check(
            d == 0,
            "framebuffer byte-identical after restore + 100 more frames",
        );
        ck.check(
            b_cycles == ref_cycles,
            "cycle count identical (restored run ends where the reference ends)",
        );
    }

    // --- meaningfulness: the ROM must actually change the framebuffer ------
    // (otherwise a corrupted restore could still match; guard against a
    // vacuous pass on a static screen).
    let dyn_px = fb_diff(&fb_at_s, &fb_ref);
    eprintln!(
        "  dynamics: {} px differ between frame 100 and frame 200",
        dyn_px
    );
    ck.check(
        dyn_px > 0,
        "ROM is dynamic over the test window (test is meaningful)",
    );

    // --- file round-trip (exercises save_file/load_file, the CLI path) -----
    let tmp = concat!(env!("CARGO_MANIFEST_DIR"), "/.savestate_rt.tmp");
    {
        let mut a = boot();
        a.run_to_cycle(s, 0);
        ck.check(
            a.save_state_file(tmp).is_ok(),
            "save_file writes a state file",
        );
    }
    {
        let mut c = boot();
        ck.check(c.load_state_file(tmp).is_ok(), "load_file reads it back");
        c.run_to_cycle(t, 0);
        let fb_c = c.fb().to_vec();
        ck.check(
            fb_diff(&fb_ref, &fb_c) == 0,
            "file round-trip framebuffer identical",
        );
    }
    std::fs::remove_file(tmp).ok();

    // --- failure modes must be LOUD, never silent --------------------------
    // (a) wrong version
    {
        let mut bad = blob.clone();
        bad[8] = 99;
        bad[9] = 0;
        bad[10] = 0;
        bad[11] = 0; // version = 99
        let mut x = boot();
        let r = x.load_state_blob(&bad);
        ck.check(r.is_err(), "wrong-version file is rejected");
        let msg = r.unwrap_err();
        ck.check(!msg.is_empty(), "wrong-version rejection carries a message");
        eprintln!("  wrong-version -> {}", msg);
    }
    // (b) bad magic
    {
        let mut bad = blob.clone();
        bad[0] = b'X';
        let mut x = boot();
        let r = x.load_state_blob(&bad);
        ck.check(r.is_err(), "bad-magic file is rejected");
        eprintln!("  bad-magic     -> {}", r.unwrap_err());
    }
    // (c) truncated
    {
        let bad = blob[..blob.len() / 2].to_vec();
        let mut x = boot();
        let r = x.load_state_blob(&bad);
        ck.check(r.is_err(), "truncated file is rejected");
        eprintln!("  truncated     -> {}", r.unwrap_err());
    }

    eprintln!(
        "== savestate: {}/{} checks passed ==",
        ck.n - ck.fails,
        ck.n
    );
    // The C++ harness (gba_savestate_tests, scroll.gba) has exactly 11
    // check() calls -- this port mirrors them 1:1 (grep -c 'check(' = 11).
    if ck.n != 11 {
        return Err(format!("check count {} != 11 (C++ parity)", ck.n));
    }
    if ck.fails != 0 {
        return Err(format!("{} savestate checks failed", ck.fails));
    }
    Ok(())
}

#[test]
fn savestate_round_trip() {
    // 64 MB stack: several sequential ~554 KB Machines + harness frames.
    let h = std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(run_all)
        .expect("spawn big-stack thread");
    match h.join() {
        Ok(Ok(())) => {}
        Ok(Err(e)) => panic!("savestate: {}", e),
        Err(p) => std::panic::resume_unwind(p),
    }
}
