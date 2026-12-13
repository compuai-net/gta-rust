//! CPU-level parity gate for the native SWI #6 (Div) bridge
//! (gba-core cpu.rs `svc_div`), independent of any ROM.
//!
//! Retail semantics (cross-checked against gba-emulator C++ cpu.cpp svcDiv
//! and the GBA BIOS reference): r0 = a/b (truncate toward zero),
//! r1 = a%b (sign of dividend), r3 = |q|; b == 0 leaves the registers
//! unchanged (documented simplification -- retail hangs);
//! i32::MIN / -1 wraps to 0x80000000.
//!
//! Case 17 (MAX32 / -1) guards a table-authoring trap: the expected
//! quotient is -0x7FFFFFFF = 0x80000001, NOT NEG(MAX32) (which is
//! 0x7FFFFFFF and would pass vacuously).
use gba_core::machine::Machine;

const CASES: &[(i32, i32, u32, u32)] = &[
    (7, 2, 3, 1),
    (-7, 2, 0xFFFF_FFFD, 0xFFFF_FFFF),
    (7, -2, 0xFFFF_FFFD, 1),
    (-7, -2, 3, 0xFFFF_FFFF),
    (1, 1, 1, 0),
    (0, 5, 0, 0),
    (0x7FFF_FFFF, 1, 0x7FFF_FFFF, 0),
    (i32::MIN, 1, 0x8000_0000, 0),
    (i32::MIN, -1, 0x8000_0000, 0),
    (-1, -1, 1, 0),
    (100, -7, 0xFFFF_FFF2, 2),
    (-100, 7, 0xFFFF_FFF2, 0xFFFF_FFFE),
    (i32::MIN, 2, 0xC000_0000, 0),
    (i32::MIN, -2, 0x4000_0000, 0),
    (123456, -1000, 0xFFFF_FF85, 456),
    (-123456, 1000, 0xFFFF_FF85, 0xFFFF_FE38),
    (1, -1, 0xFFFF_FFFF, 0),
    (0x7FFF_FFFF, -1, 0x8000_0001, 0),
    (i32::MIN, 0x7FFF_FFFF, 0xFFFF_FFFF, 0xFFFF_FFFF),
    (25, 0, 25, 0),
    (-9, 0, 0xFFFF_FFF7, 0),
];

#[test]
fn svc_div_matches_retail_semantics() {
    let h = std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            let mut fails = 0;
            for (i, &(a, b, eq, er)) in CASES.iter().enumerate() {
                let mut cpu = gba_core::cpu::Cpu::default();
                cpu.r[0] = a as u32;
                cpu.r[1] = b as u32;
                cpu.r[3] = 0xCAFE_0000;
                cpu.svc_div();
                if cpu.r[0] != eq || cpu.r[1] != er {
                    fails += 1;
                    eprintln!(
                        "case {i}: ({a}, {b}) -> r0={:08x} (exp {:08x}) r1={:08x} (exp {:08x})",
                        cpu.r[0], eq, cpu.r[1], er
                    );
                }
            }
            fails
        })
        .expect("spawn big-stack thread");
    match h.join() {
        Ok(0) => {}
        Ok(n) => panic!("svc_div: {n} case(s) deviate from retail semantics"),
        Err(p) => std::panic::resume_unwind(p),
    }
}
