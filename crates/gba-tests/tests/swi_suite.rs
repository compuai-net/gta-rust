//! Own SWI suite ROMs (tools/gen_swi_suite.py) -- project-native SWI #6
//! (Div) parity gate.
//!
//! The ROMs run 21 signed-division cases (including i32::MIN edge cases and
//! the documented b==0 simplification) through `svc #6` and post the verdict
//! into EWRAM:
//!   0x0200AB00 = fail count, 0x0200AB04 = first failing case index
//!   (0xFFFFFFFF = none). Entry first stores the 0xDEADBEEF sentinel, so a
//!   ROM that never finishes the loop (broken SWI path, hang, crash) leaves
//!   the sentinel behind and FAILS the gate -- no false "pass" from a fresh
//!   (zero-filled) EWRAM.
//!
//! swi_div.gba        executes `svc #6` directly in ARM mode.
//! swi_div_thumb.gba  routes the SWI through a genuine THUMB island
//!                    (`svc #6` 0xDF06 + `bx lr` 0x4770, lr preloaded with
//!                    `add lr, pc, #0`), exercising the THUMB svc decode
//!                    path of the native SWI bridge in gba-core cpu.rs.
//!
//! Big-stack thread: Machine is ~554 KB and cargo runs tests concurrently
//! (see the Phase-5 stack-overflow lesson).
use gba_core::machine::{Machine, SavOpts};
use gba_core::ppu::K_FRAME_CYCLES;

const ROM_ARM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/data/swi_div.gba");
const ROM_THUMB: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/data/swi_div_thumb.gba");
const VERDICT: u32 = 0x0200_AB00;
const FIRST_FAIL: u32 = 0x0200_AB04;
const SENTINEL: u32 = 0xDEAD_BEEF;

fn run_one(rom: &str, label: &str) -> Result<(), String> {
    let mut m = Machine::new();
    if !m.boot(
        rom,
        &SavOpts {
            path: "/dev/null".into(),
            ..Default::default()
        },
    ) {
        return Err(format!("{label}: boot failed"));
    }
    // The suite finishes in a few thousand cycles; 2 frames is generous.
    m.run_to_cycle(2 * K_FRAME_CYCLES, 0);
    let fails = m.bus.read32(VERDICT, 0, false);
    let first = m.bus.read32(FIRST_FAIL, 0, false);
    if fails == SENTINEL {
        return Err(format!(
            "{label}: loop never completed (sentinel 0xDEADBEEF at {VERDICT:08X}) -- \
             SWI path broken or ROM hung"
        ));
    }
    if fails != 0 {
        return Err(format!(
            "{label}: {fails} case(s) failed, first failing index {first}"
        ));
    }
    if first != 0xFFFF_FFFF {
        return Err(format!(
            "{label}: fail count 0 but first-fail index {first:#X}"
        ));
    }
    Ok(())
}

fn run_all() -> Result<(), String> {
    run_one(ROM_ARM, "swi_div.gba (ARM svc #6)")?;
    run_one(ROM_THUMB, "swi_div_thumb.gba (THUMB island svc #6)")
}

#[test]
fn swi_div_suite_arm_and_thumb() {
    let h = std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(run_all)
        .expect("spawn big-stack thread");
    match h.join() {
        Ok(Ok(())) => {}
        Ok(Err(e)) => panic!("swi suite: {e}"),
        Err(p) => std::panic::resume_unwind(p),
    }
}
