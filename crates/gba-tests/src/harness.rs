//! harness.rs -- CPU parity harnesses (Rust rewrite of the C++ acceptance
//! harnesses tests/cpu_arm_test.cpp and tests/cpu_thumb_test.cpp).
//!
//! Both harnesses produce the SAME stdout as their C++ counterparts -- same
//! line formats, same FNV-1a checksums, same counter semantics -- so the
//! gba-tests golden files (copied verbatim from the C++ repo's tests/golden/)
//! compare byte-for-byte. That is the Phase 3.1 oracle: reproducing
//! cpu_arm.txt / cpu_thumb.txt exactly proves the Rust CPU interpreter is
//! bit-identical to the C++ reference on every encoded case (56 ARM +
//! 39 Thumb table cases + 7 hand-coded exception/IRQ/Div flows).

use crate::cpu_cases_data::{CPU_CASES, NUM_CPU_CASES};
use crate::cpu_thumb_cases_data::{CPU_THUMB_CASES, NUM_CPU_THUMB_CASES};
use crate::testbus::{TestBus, EWRAM_BASE};
use gba_core::bus::MemBus;
use gba_core::cpu::{Cpu, MODE_IRQ, MODE_USR};

/// FNV-1a over bytes (same as the C++ harnesses' fnv1a).
pub fn fnv1a(h: u64, data: &[u8]) -> u64 {
    let mut h = h;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

/// True when CPU_TRACE is set (C++: `std::getenv("CPU_TRACE")` non-NULL,
/// even for an empty value).
fn trace_on() -> bool {
    std::env::var("CPU_TRACE").is_ok()
}

/// Assert evaluation shared by both harnesses (kinds match
/// gen_cpu_tests.py / gen_cpu_thumb_tests.py):
/// A_REG=0 A_N=1 A_Z=2 A_C=3 A_V=4 A_MEM32=5 A_MEM8=6 A_MEM16=7.
fn eval_assert(cpu: &mut Cpu, bus: &mut TestBus, kind: u32, idx: u32, val: u32) -> (bool, u32) {
    match kind {
        0 => {
            let g = cpu.r[idx as usize];
            (g == val, g)
        } // A_REG
        1 => {
            let g = cpu.flag_n() as u32;
            (g == val, g)
        } // A_N
        2 => {
            let g = cpu.flag_z() as u32;
            (g == val, g)
        } // A_Z
        3 => {
            let g = cpu.flag_c() as u32;
            (g == val, g)
        } // A_C
        4 => {
            let g = cpu.flag_v() as u32;
            (g == val, g)
        } // A_V
        5 => {
            let g = bus.read32(idx, 0, false);
            (g == val, g)
        } // A_MEM32
        6 => {
            let g = bus.read8(idx, 0, true) as u32;
            (g == val, g)
        } // A_MEM8
        7 => {
            let g = bus.read16(idx, 0, true) as u32;
            (g == val, g)
        } // A_MEM16
        _ => (false, 0),
    }
}

// ============================ ARM harness ==================================

/// Runs every case in the converted table (tests/asm/cpu_cases.inc, produced
/// by keystone-engine encodings) on a fresh Cpu and checks registers / CPSR
/// flags / EWRAM contents against hand-computed expected values.
/// Deterministic stdout + FNV-1a checksum => golden-comparable.
/// Returns the exact C++ stdout.
pub fn run_cpu_arm() -> String {
    let mut out = String::new();
    let mut bus = TestBus::new();
    let mut cpu = Cpu::new();

    let mut total_pass: u32 = 0;
    let mut total_fail: u32 = 0;
    let mut assert_fails: u32 = 0;
    let mut checksum = FNV_OFFSET;
    let trace = trace_on();

    for k in CPU_CASES {
        // hermetic EWRAM: zero, load program, apply presets
        bus.ewram.fill(0);
        for i in 0..k.prog_len {
            bus.write32(EWRAM_BASE + 4 * i, k.prog[i as usize], 0);
        }
        for i in 0..k.npreset {
            let p = &k.presets[i as usize];
            bus.write32(p.addr, p.val, 0);
        }

        cpu.reset(EWRAM_BASE); // r[15]=EWRAM_BASE+8, boot mode, regs 0
        for i in 0..15 {
            cpu.r[i] = k.init_r[i]; // r[15] untouched
        }
        cpu.cpsr = k.init_cpsr;
        cpu.thumb = false;
        if trace {
            let name = k.name.to_string();
            cpu.trace_instr = Some(Box::new(move |pc, raw, r, _cpsr| {
                println!(
                    "    [{name}] pc={pc:08x} w={raw:08x} r0={:08x} r1={:08x} r2={:08x} r14={:08x} r15={:08x}",
                    r[0], r[1], r[2], r[14], r[15]
                );
            }));
        }

        for _ in 0..k.max_steps {
            cpu.step(&mut bus);
        }
        cpu.trace_instr = None;

        let mut n_ok: u32 = 0;
        for a in 0..k.na {
            let asrt = &k.asserts[a as usize];
            let (ok, got) = eval_assert(&mut cpu, &mut bus, asrt.kind, asrt.idx, asrt.val);
            if ok {
                n_ok += 1;
            } else {
                assert_fails += 1;
            }
            checksum = fnv1a(checksum, &asrt.kind.to_le_bytes());
            checksum = fnv1a(checksum, &got.to_le_bytes());
            checksum = fnv1a(checksum, &[ok as u8]);
        }
        checksum = fnv1a(checksum, k.name.as_bytes());
        checksum = fnv1a(checksum, &n_ok.to_le_bytes());

        let case_pass = n_ok == k.na;
        if case_pass {
            total_pass += 1;
        } else {
            total_fail += 1;
        }
        out.push_str(&format!(
            "[cpu-arm] {:<22} {}  ({}/{} asserts)\n",
            k.name,
            if case_pass { "PASS" } else { "FAIL" },
            n_ok,
            k.na
        ));
    }

    out.push_str(&format!(
        "[cpu-arm] TOTAL {}/{} cases passed, {} assert failures\n",
        total_pass, NUM_CPU_CASES, assert_fails
    ));
    out.push_str(&format!("[cpu-arm] CHECKSUM {:016x}\n", checksum));
    let _ = total_fail; // golden TOTAL prints totalPass only (C++ parity)
    out
}

// =========================== Thumb harness =================================

/// Hand-coded section runner (C++ `handRun` lambda): fresh EWRAM + reset,
/// setup, optional trace, check -> one PASS/FAIL line + detail folded into
/// the checksum. Counter semantics per the C++ source: ok -> totalPass++,
/// else totalFail++ AND assertFails++.
#[allow(clippy::too_many_arguments)]
fn hand_run(
    cpu: &mut Cpu,
    bus: &mut TestBus,
    out: &mut String,
    checksum: &mut u64,
    total_pass: &mut u32,
    assert_fails: &mut u32,
    name: &str,
    trace: bool,
    setup: impl FnOnce(&mut Cpu, &mut TestBus),
    check: impl FnOnce(&mut Cpu, &mut TestBus) -> (bool, u32),
) {
    bus.ewram.fill(0);
    cpu.reset(EWRAM_BASE);
    setup(cpu, bus);
    if trace {
        let name = name.to_string();
        cpu.trace_instr = Some(Box::new(move |pc, raw, r, _cpsr| {
            println!(
                "    [{name}] pc={pc:08x} raw={raw:08x} r0={:08x} r1={:08x} r2={:08x} r3={:08x} r13={:08x} r14={:08x} r15={:08x}",
                r[0], r[1], r[2], r[3], r[13], r[14], r[15]
            );
        }));
    }
    let (ok, detail) = check(cpu, bus);
    cpu.trace_instr = None;
    *checksum = fnv1a(*checksum, name.as_bytes());
    *checksum = fnv1a(*checksum, &[ok as u8]);
    *checksum = fnv1a(*checksum, &detail.to_le_bytes());
    if ok {
        *total_pass += 1;
    } else {
        *assert_fails += 1; // C++: totalFail++ too; golden prints totalPass
    }
    out.push_str(&format!(
        "[cpu-thumb] {:<22} {}  (detail={:08x})\n",
        name,
        if ok { "PASS" } else { "FAIL" },
        detail
    ));
}

/// Part 1: generated table (cpu_thumb_cases.inc, manual ARMv4T encodings +
/// capstone round-trip; stepped exactly prog_len halfwords so zero padding
/// cannot clobber flags). Part 2: seven hand-coded multi-instruction /
/// multi-mode sections. Returns the exact C++ stdout.
pub fn run_cpu_thumb() -> String {
    let mut out = String::new();
    let mut bus = TestBus::new();
    let mut cpu = Cpu::new();

    let mut total_pass: u32 = 0;
    let mut assert_fails: u32 = 0;
    let mut checksum = FNV_OFFSET;
    let trace = trace_on();

    // ================= Part 1: generated table =================
    for k in CPU_THUMB_CASES {
        bus.ewram.fill(0);
        for i in 0..k.prog_len {
            bus.write16(EWRAM_BASE + 2 * i, k.prog[i as usize], 0);
        }
        for i in 0..k.npreset {
            let p = &k.presets[i as usize];
            bus.write32(p.addr, p.val, 0);
        }

        cpu.reset(EWRAM_BASE); // r[15]=EWRAM_BASE+8, regs 0
        for i in 0..15 {
            cpu.r[i] = k.init_r[i]; // r[15] untouched
        }
        cpu.cpsr = k.init_cpsr;
        cpu.thumb = k.thumb;
        if trace {
            let name = k.name.to_string();
            cpu.trace_instr = Some(Box::new(move |pc, raw, r, _cpsr| {
                println!(
                    "    [{name}] pc={pc:08x} hw={raw:04x} r0={:08x} r1={:08x} r2={:08x} r13={:08x} r14={:08x} r15={:08x}",
                    r[0], r[1], r[2], r[13], r[14], r[15]
                );
            }));
        }

        // Step exactly the program's halfwords: the table cases are
        // straight-line, and running the zero padding after the program would
        // clobber flags (padding 0x0000 = LSL Rd,Rs,#0 -> setFlags(N=0,Z=0)),
        // breaking flag asserts.
        for _ in 0..k.prog_len {
            cpu.step(&mut bus);
        }
        cpu.trace_instr = None;

        let mut n_ok: u32 = 0;
        for a in 0..k.na {
            let asrt = &k.asserts[a as usize];
            let (ok, got) = eval_assert(&mut cpu, &mut bus, asrt.kind, asrt.idx, asrt.val);
            if ok {
                n_ok += 1;
            } else {
                assert_fails += 1;
            }
            checksum = fnv1a(checksum, &asrt.kind.to_le_bytes());
            checksum = fnv1a(checksum, &got.to_le_bytes());
            checksum = fnv1a(checksum, &[ok as u8]);
        }
        checksum = fnv1a(checksum, k.name.as_bytes());
        checksum = fnv1a(checksum, &n_ok.to_le_bytes());

        let case_pass = n_ok == k.na;
        if case_pass {
            total_pass += 1;
        }
        out.push_str(&format!(
            "[cpu-thumb] {:<22} {}  ({}/{} asserts)\n",
            k.name,
            if case_pass { "PASS" } else { "FAIL" },
            n_ok,
            k.na
        ));
    }

    // ================= Part 2: hand-coded sections =================
    let vec = EWRAM_BASE + 0x8000; // vector base inside EWRAM

    // ---- hand_bx: ARM --BX--> Thumb --BX--> ARM ----
    hand_run(
        &mut cpu,
        &mut bus,
        &mut out,
        &mut checksum,
        &mut total_pass,
        &mut assert_fails,
        "hand_bx",
        trace,
        |cpu, bus| {
            let thumb = EWRAM_BASE + 0x100;
            let arm_after = EWRAM_BASE + 0x200;
            bus.write32(EWRAM_BASE, 0xE12F_FF10, 0); // ARM: bx r0
            bus.write16(thumb, 0x2142, 0); //           Thumb: movs r1,#0x42
            bus.write16(thumb + 2, 0x4710, 0); //       Thumb: bx r2
            bus.write32(arm_after, 0xE3A0_3077, 0); // ARM: mov r3,#0x77
            cpu.r[0] = thumb | 1; //          T bit set -> BX into Thumb
            cpu.r[2] = arm_after; //          T bit clear -> BX back into ARM
            cpu.thumb = false; //             start in ARM
        },
        |cpu, bus| {
            for _ in 0..6 {
                cpu.step(bus);
            }
            let ok = cpu.r[1] == 0x42 && cpu.r[3] == 0x77 && !cpu.thumb;
            let detail = cpu.r[1].wrapping_shl(24)
                | (cpu.r[3] & 0xFF_FFFF)
                | if cpu.thumb { 0x100 } else { 0 };
            (ok, detail)
        },
    );

    // ---- hand_svc: Thumb SWI -> SVC -> ARM handler -> MOVS PC,LR ----
    hand_run(
        &mut cpu,
        &mut bus,
        &mut out,
        &mut checksum,
        &mut total_pass,
        &mut assert_fails,
        "hand_svc",
        trace,
        |cpu, bus| {
            bus.write16(EWRAM_BASE, 0xDF12, 0); //      Thumb: swi #0x12
            bus.write16(EWRAM_BASE + 2, 0x2099, 0); //  Thumb: movs r0,#0x99
            bus.write32(vec + 0x08, 0xE3A0_7053, 0); // SVC handler: mov r7,#0x53
            bus.write32(vec + 0x0C, 0xE1B0_F00E, 0); //           movs pc,lr
            cpu.vector_base = vec;
            cpu.cpsr = 0x10; // USER mode so SWI switches to SVC
            cpu.thumb = true; // main code is Thumb
        },
        |cpu, bus| {
            for _ in 0..8 {
                cpu.step(bus);
            }
            let ok = cpu.r[7] == 0x53 && cpu.r[0] == 0x99 && cpu.thumb && cpu.mode() == MODE_USR;
            let detail = cpu.r[7].wrapping_shl(24)
                | (cpu.r[0] & 0xFF_FFFF)
                | if cpu.thumb { 0x100 } else { 0 }
                | if cpu.mode() == MODE_USR { 0x200 } else { 0 };
            (ok, detail)
        },
    );

    // ---- hand_irq: IE/IF + IME -> IRQ dispatch -> handler -> return ----
    hand_run(
        &mut cpu,
        &mut bus,
        &mut out,
        &mut checksum,
        &mut total_pass,
        &mut assert_fails,
        "hand_irq",
        trace,
        |cpu, bus| {
            bus.write16(EWRAM_BASE, 0x2011, 0); //          Thumb: movs r0,#0x11
            bus.write32(vec + 0x18, 0xE3A0_60EE, 0); //    IRQ handler: mov r6,#0xEE
            bus.write32(vec + 0x1C, 0xE25E_F000, 0); //              subs pc,lr,#0
            cpu.vector_base = vec;
            cpu.cpsr = 0x10; //              USER, I clear (unmasked)
            cpu.thumb = true; //             main code is Thumb
                              // IME is the MMIO register 0x04000208 -- enable it via the
                              // register (step()'s per-boundary sync reads it from there;
                              // writing the cpu.ime member directly would be wiped).
            bus.write16(0x0400_0208, 1, 0); // master enable on
            bus.write16(0x0400_0200, 0x0001, 0); // IE  = timer0
            bus.raise_irq(0x0001); //          IF  = timer0 pending (device hook:
                                   // a plain write would be W1C-cleared)
        },
        |cpu, bus| {
            // Step 1: IRQ taken at the boundary (main instruction not executed).
            cpu.step(bus);
            let entered_irq = cpu.mode() == MODE_IRQ && cpu.cpsr & 0x80 != 0;
            // Acknowledge: clear the IF bit (write-1-to-clear), then run handler.
            bus.write16(0x0400_0202, 0x0001, 0); // ack IF via captured bus
            cpu.step(bus); // handler[0]: mov r6,#0xEE
            cpu.step(bus); // handler[1]: subs pc,lr,#0 -> restore + return
            let ret_ok =
                cpu.r[6] == 0xEE && cpu.mode() == MODE_USR && cpu.thumb && cpu.cpsr & 0x80 == 0;
            let ok = entered_irq && ret_ok;
            let detail = cpu.r[6].wrapping_shl(24)
                | if entered_irq { 0x100 } else { 0 }
                | if ret_ok { 0x200 } else { 0 }
                | (cpu.mode() & 0xFF);
            (ok, detail)
        },
    );

    // ---- hand_ei_irq: ei() delay -- pending IRQ waits for the NEXT boundary ----
    // step() order: poll_irq() runs BEFORE the ei_pending->ime raise, so an
    // IRQ pending across the ei() boundary must NOT fire there (gboy EI-delay
    // lesson); it fires at the following boundary.
    hand_run(
        &mut cpu,
        &mut bus,
        &mut out,
        &mut checksum,
        &mut total_pass,
        &mut assert_fails,
        "hand_ei_irq",
        trace,
        |cpu, bus| {
            bus.write16(EWRAM_BASE, 0x2011, 0); //          Thumb: movs r0,#0x11
            bus.write32(vec + 0x18, 0xE25E_F000, 0); //    IRQ handler: subs pc,lr,#0
            cpu.vector_base = vec;
            cpu.cpsr = 0x10; //              USER, I clear (unmasked)
            cpu.thumb = true; //             main code is Thumb
            cpu.di(bus); //                  belt-and-braces: ime=false
            cpu.ei(); //                     ei() schedules the raise
            bus.write16(0x0400_0200, 0x0001, 0); // IE  = timer0
            bus.raise_irq(0x0001); //          IF  = timer0 pending
        },
        |cpu, bus| {
            // Boundary 1: poll_irq sees ime==false -> NO irq (EI delay); the
            // raise lands after the check, then the main instruction runs.
            cpu.step(bus);
            let no_early_irq = cpu.mode() == MODE_USR && cpu.r[0] == 0x11;
            // Boundary 2: ime==true now -> IRQ fires.
            cpu.step(bus);
            let entered_irq = cpu.mode() == MODE_IRQ && cpu.cpsr & 0x80 != 0;
            bus.write16(0x0400_0202, 0x0001, 0); // ack IF (write-1-to-clear)
            cpu.step(bus); // handler: subs pc,lr,#0 -> restore CPSR + return
            let ret_ok = cpu.mode() == MODE_USR && cpu.thumb && cpu.cpsr & 0x80 == 0;
            let ok = no_early_irq && entered_irq && ret_ok;
            let detail = (if no_early_irq { 1 } else { 0 })
                | (if entered_irq { 2 } else { 0 })
                | (if ret_ok { 4 } else { 0 });
            (ok, detail)
        },
    );

    // ---- hand_svc_div_arm: ARM SWI #6 (Div) -> native quotient/remainder ----
    // Retail `swi #(n<<16)`: word 0xEF060000 = Div (number byte at [lr-2]).
    // r0=65536, r1=126 -> r0=520, r1=16, r3=520. This is the exact call
    // SpongeBob's IWRAM audio driver makes during ring init.
    hand_run(
        &mut cpu,
        &mut bus,
        &mut out,
        &mut checksum,
        &mut total_pass,
        &mut assert_fails,
        "hand_svc_div_arm",
        trace,
        |cpu, bus| {
            bus.write32(EWRAM_BASE, 0xEF06_0000, 0); // ARM: swi #0x60000 (Div)
            bus.write32(EWRAM_BASE + 4, 0xE1A0_0000, 0); // ARM: nop (sentinel)
            bus.write32(vec + 0x08, 0xE1B0_F00E, 0); // SVC handler: movs pc,lr
            cpu.vector_base = vec;
            cpu.cpsr = 0x10; // USER mode so SWI switches to SVC
            cpu.thumb = false; // main code is ARM
            cpu.r[0] = 65536;
            cpu.r[1] = 126;
        },
        |cpu, bus| {
            for _ in 0..6 {
                cpu.step(bus);
            }
            let ok = cpu.r[0] == 520 && cpu.r[1] == 16 && cpu.r[3] == 520 && cpu.mode() == MODE_USR;
            let detail = (cpu.r[0] & 0xFFFF)
                | ((cpu.r[1] & 0xFF) << 16)
                | if cpu.r[3] == 520 { 0x1_0000 } else { 0 }
                | if cpu.mode() == MODE_USR { 0x2_0000 } else { 0 };
            (ok, detail)
        },
    );

    // ---- hand_svc_div_thumb: Thumb SWI #6 (Div) -> same native result ----
    // Thumb `swi #6` = 0xDF06; number = imm8. -7 / 2 = -3 (truncate toward
    // zero), rem = -1 (sign of dividend), |q| = 3.
    hand_run(
        &mut cpu,
        &mut bus,
        &mut out,
        &mut checksum,
        &mut total_pass,
        &mut assert_fails,
        "hand_svc_div_thumb",
        trace,
        |cpu, bus| {
            bus.write16(EWRAM_BASE, 0xDF06, 0); //     Thumb: swi #6 (Div)
            bus.write16(EWRAM_BASE + 2, 0x2277, 0); // Thumb: movs r2,#0x77 (sentinel)
            bus.write32(vec + 0x08, 0xE1B0_F00E, 0); // SVC handler: movs pc,lr
            cpu.vector_base = vec;
            cpu.cpsr = 0x10; // USER
            cpu.thumb = true; // main code is Thumb
            cpu.r[0] = (-7i32) as u32;
            cpu.r[1] = 2;
        },
        |cpu, bus| {
            for _ in 0..4 {
                cpu.step(bus);
            }
            let ok = cpu.r[0] == (-3i32) as u32
                && cpu.r[1] == (-1i32) as u32
                && cpu.r[3] == 3
                && cpu.r[2] == 0x77
                && cpu.thumb
                && cpu.mode() == MODE_USR;
            let detail = (cpu.r[0] & 0xFF_FFFF)
                | ((cpu.r[3] & 0xF) << 24)
                | if cpu.thumb { 0x100 } else { 0 }
                | if cpu.mode() == MODE_USR { 0x200 } else { 0 };
            (ok, detail)
        },
    );

    // ---- hand_svc_noop: an unimplemented SWI number is a no-op ----
    // ARM swi #0x030000 (number 3, SoftwareSoftReset -- unimplemented in both
    // bridges) -> the native side does nothing; r0/r1 are unchanged and
    // execution returns cleanly. Number 5 guarded this path before SWI 0x04/0x05
    // (IntrWait/VBlankIntrWait) became native -- see Cpu::svc_intr_wait.
    hand_run(
        &mut cpu,
        &mut bus,
        &mut out,
        &mut checksum,
        &mut total_pass,
        &mut assert_fails,
        "hand_svc_noop",
        trace,
        |cpu, bus| {
            bus.write32(EWRAM_BASE, 0xEF03_0000, 0); // ARM: swi #0x030000
            bus.write32(EWRAM_BASE + 4, 0xE3A0_3077, 0); // ARM: mov r3,#0x77
            bus.write32(vec + 0x08, 0xE1B0_F00E, 0); // SVC handler: movs pc,lr
            cpu.vector_base = vec;
            cpu.cpsr = 0x10;
            cpu.thumb = false;
            cpu.r[0] = 0x1234;
            cpu.r[1] = 0x5678;
        },
        |cpu, bus| {
            for _ in 0..5 {
                cpu.step(bus);
            }
            let ok = cpu.r[0] == 0x1234
                && cpu.r[1] == 0x5678
                && cpu.r[3] == 0x77
                && cpu.mode() == MODE_USR;
            let detail = (cpu.r[0] & 0xFFFF)
                | ((cpu.r[3] & 0xFF) << 16)
                | if cpu.mode() == MODE_USR {
                    0x100_0000
                } else {
                    0
                };
            (ok, detail)
        },
    );

    out.push_str(&format!(
        "[cpu-thumb] TOTAL {}/{} cases passed, {} assert failures\n",
        total_pass,
        NUM_CPU_THUMB_CASES + 7,
        assert_fails
    ));
    out.push_str(&format!("[cpu-thumb] CHECKSUM {:016x}\n", checksum));
    out
}
