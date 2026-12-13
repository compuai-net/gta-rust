//! Machine boot + cycle-loop parity tests (Phase 3.3).
//!
//! Gates (C++ reference = gba-emulator/src/core/machine.cpp + the driver
//! output of `gba_cli --rom tests/roms/dummy.gba --frames 10`):
//!   * boot() register/hand-off sequence (incl. the faithful r[15]
//!     overwrite -- the documented latent bug the goldens were recorded
//!     with) and the cart header parse of dummy.gba.
//!   * run_to_cycle() refuses to step an un-booted CPU (booted guard).
//!   * 10 frames of dummy.gba == exactly 2,808,960 cycles (10 x 280,896),
//!     the value the C++ CLI prints ("ran 10 frames, 2808960 cycles").
//!   * heartbeat line format (C++ fprintf string, 1:1).

use gba_core::machine::{heartbeat_line, Machine, SavOpts};
use gba_core::ppu::K_FRAME_CYCLES;

const ROM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/data/dummy.gba");

#[test]
fn boot_handoff_matches_cpp() {
    let mut m = Machine::new();
    assert!(m.boot(ROM, &SavOpts::default()), "dummy.gba must load");

    // Cart header parse (C++ CLI output: title="GBADUMMY" code="" size=1024
    // save=auto checksum=BAD fixed=0x00(BAD)).
    assert!(m.cart.valid);
    assert_eq!(m.cart.rom_size, 1024);
    assert_eq!(m.cart.title_str(), "GBADUMMY");
    assert_eq!(m.cart.game_code_str(), "");
    assert!(
        !m.cart.checksum_ok,
        "dummy.gba header checksum is BAD (C++ agrees)"
    );
    assert_eq!(m.cart.fixed, 0x00);
    assert!(!m.cart.fixed_ok);

    // BIOS-less hand-off (machine.cpp boot()): SVC-stack 0x03007FE0, the
    // faithful r[15] overwrite to the cart entry, IME off, CPSR.I unmasked.
    assert_eq!(m.cpu.r[13], 0x0300_7FE0, "GBATEK SP_svc");
    assert_eq!(
        m.cpu.r[15], 0x0800_0000,
        "the documented latent overwrite must be reproduced faithfully"
    );
    assert!(!m.cpu.ime);
    assert_eq!(
        m.cpu.cpsr & 0x80,
        0,
        "CPSR.I unmasked (commercial-cart reliance)"
    );
    assert_eq!(
        m.cpu.cpsr, 0x50,
        "USER boot mode 0x10 | 0xC0, then I cleared"
    );
    assert!(m.booted);

    // .sav path resolution (Phase 5 seam: sav_loaded stays false, exactly
    // like the C++ loadFile() failing without a .sav file).
    assert_eq!(m.sav_path, format!("{ROM}.sav"));
    assert!(!m.sav_loaded);
}

#[test]
fn boot_failure_is_reported() {
    let mut m = Machine::new();
    assert!(!m.boot("/nonexistent/no-such-rom.gba", &SavOpts::default()));
    assert!(!m.booted);
}

#[test]
fn run_to_cycle_refuses_without_boot() {
    // The Windows parked-CPU hardening: stepping an un-reset CPU would fetch
    // at r[15]-8 = 0xfffffff8. Loud refusal, zero cycles executed.
    let mut m = Machine::new();
    m.run_to_cycle(1_000, 0);
    assert_eq!(m.cpu.cycles, 0, "un-booted CPU must never be stepped");
    assert!(!m.booted);
}

#[test]
fn ten_frames_cycle_parity() {
    // C++ CLI: "ran 10 frames, 2808960 cycles" -- the budget is
    // frames * Ppu::kFrameCycles = 10 * 280,896.
    let mut m = Machine::new();
    assert!(m.boot(ROM, &SavOpts::default()));
    m.run_to_cycle(10 * K_FRAME_CYCLES, 0);
    assert_eq!(m.cpu.cycles, 2_808_960);
}

#[test]
fn run_frame_advances_one_frame() {
    let mut m = Machine::new();
    assert!(m.boot(ROM, &SavOpts::default()));
    let ran = m.run_frame();
    assert!(
        (K_FRAME_CYCLES..=K_FRAME_CYCLES + 16).contains(&ran),
        "run_frame must land on the frame budget (+ at most one instruction overshoot), got {ran}"
    );
    // A second frame continues from the current cycle count.
    let start = m.cpu.cycles;
    let ran2 = m.run_frame();
    assert!((K_FRAME_CYCLES..=K_FRAME_CYCLES + 16).contains(&ran2));
    assert_eq!(m.cpu.cycles, start + ran2);
}

#[test]
fn heartbeat_line_format() {
    // C++ format (machine.cpp):
    // "[hb] cyc=%llu pc=0x%08x stub=%d r0=0x%08x r1=0x%08x sp=0x%08x
    //  cpsr=0x%02x ie=0x%02x if=0x%02x im=%d"
    let mut r = [0u32; 16];
    r[0] = 0xDEAD_BEEF;
    r[1] = 0x1234_5678;
    r[13] = 0x0300_7FE0;
    r[15] = 0x0800_0000;
    let line = heartbeat_line(1_234_567, 0x0800_0000, false, &r, 0x50, 0x00, 0x01, 0);
    assert_eq!(
        line,
        "[hb] cyc=1234567 pc=0x08000000 stub=0 r0=0xdeadbeef r1=0x12345678 \
         sp=0x03007fe0 cpsr=0x50 ie=0x00 if=0x01 im=0"
    );
    // IWRAM stub residency flag + wide ie/if values keep the C++ widths.
    let line2 = heartbeat_line(99, 0x0300_0100, true, &r, 0xD3, 0x123, 0xFF, 1);
    assert_eq!(
        line2,
        "[hb] cyc=99 pc=0x03000100 stub=1 r0=0xdeadbeef r1=0x12345678 \
         sp=0x03007fe0 cpsr=0xd3 ie=0x123 if=0xff im=1"
    );
}
