//! Processor-level parity gate fed by the SWITESTS ROM's OWN Div test suite.
//!
//! The 346 (a, b) pairs below were captured AT RUNTIME from the user's
//! test ROM (title "SWITESTS", SWI suite) by executing its Div runner
//! (0x08001428) in this emulator and hooking the instruction trace:
//!   * hook @ 0x080014a0 (post-`ldm`)  => a, b inputs
//!   * hook @ 0x080014b4 (post-`svc`)  => measured q, r
//!
//! Extraction pipeline: gba-core example `romvec_capture` +
//! `tools/extract_rom_vectors.py` (see docs/swi-gap-report.md).
//!
//! The ROM's suite covers a 19x18 dividend/divisor cross-product plus its
//! overflow subtest (i32::MIN / -1) and zero-divisor subtest (b == 0).
//! Expected results are derived INDEPENDENTLY here from retail semantics
//! (Rust native i32 division truncates toward zero; remainder takes the
//! sign of the dividend) -- NOT copied from the emulator's own output,
//! so this gate is non-circular:
//!   * b == 0 -> registers left unchanged (documented simplification;
//!     retail emibios would divide by zero / hang)
//!   * i32::MIN / -1 -> wraps to 0x8000_0000, r = 0 (matches the C++
//!     reference svcDiv and the emibios divider)
use gba_core::cpu::Cpu;

const ROM_VECS: &[(u32, u32)] = &[
    (0x00000000, 0x00000000),
    (0x00000000, 0x00000001),
    (0x00000000, 0x00000002),
    (0x00000000, 0x00000007),
    (0x00000000, 0x0000000A),
    (0x00000000, 0x00000064),
    (0x00000000, 0x00003039),
    (0x00000000, 0x0000FFFF),
    (0x00000000, 0x00010000),
    (0x00000000, 0x00012345),
    (0x00000000, 0x40000000),
    (0x00000000, 0x7FFFFFFF),
    (0x00000000, 0x80000000),
    (0x00000000, 0x80000001),
    (0x00000000, 0xFFFEDCBB),
    (0x00000000, 0xFFFFFF9C),
    (0x00000000, 0xFFFFFFF6),
    (0x00000000, 0xFFFFFFF9),
    (0x00000000, 0xFFFFFFFE),
    (0x00000000, 0xFFFFFFFF),
    (0x00000001, 0x00000000),
    (0x00000001, 0x00000001),
    (0x00000001, 0x00000002),
    (0x00000001, 0x00000007),
    (0x00000001, 0x0000000A),
    (0x00000001, 0x00000064),
    (0x00000001, 0x0000FFFF),
    (0x00000001, 0x00010000),
    (0x00000001, 0x00012345),
    (0x00000001, 0x40000000),
    (0x00000001, 0x7FFFFFFF),
    (0x00000001, 0x80000000),
    (0x00000001, 0x80000001),
    (0x00000001, 0xFFFEDCBB),
    (0x00000001, 0xFFFFFF9C),
    (0x00000001, 0xFFFFFFF6),
    (0x00000001, 0xFFFFFFF9),
    (0x00000001, 0xFFFFFFFE),
    (0x00000001, 0xFFFFFFFF),
    (0x00000002, 0x00000001),
    (0x00000002, 0x00000002),
    (0x00000002, 0x00000007),
    (0x00000002, 0x0000000A),
    (0x00000002, 0x00000064),
    (0x00000002, 0x0000FFFF),
    (0x00000002, 0x00010000),
    (0x00000002, 0x00012345),
    (0x00000002, 0x40000000),
    (0x00000002, 0x7FFFFFFF),
    (0x00000002, 0x80000000),
    (0x00000002, 0x80000001),
    (0x00000002, 0xFFFEDCBB),
    (0x00000002, 0xFFFFFF9C),
    (0x00000002, 0xFFFFFFF6),
    (0x00000002, 0xFFFFFFF9),
    (0x00000002, 0xFFFFFFFE),
    (0x00000002, 0xFFFFFFFF),
    (0x00000007, 0x00000001),
    (0x00000007, 0x00000002),
    (0x00000007, 0x00000007),
    (0x00000007, 0x0000000A),
    (0x00000007, 0x00000064),
    (0x00000007, 0x0000FFFF),
    (0x00000007, 0x00010000),
    (0x00000007, 0x00012345),
    (0x00000007, 0x40000000),
    (0x00000007, 0x7FFFFFFF),
    (0x00000007, 0x80000000),
    (0x00000007, 0x80000001),
    (0x00000007, 0xFFFEDCBB),
    (0x00000007, 0xFFFFFF9C),
    (0x00000007, 0xFFFFFFF6),
    (0x00000007, 0xFFFFFFF9),
    (0x00000007, 0xFFFFFFFE),
    (0x00000007, 0xFFFFFFFF),
    (0x0000000A, 0x00000001),
    (0x0000000A, 0x00000002),
    (0x0000000A, 0x00000007),
    (0x0000000A, 0x0000000A),
    (0x0000000A, 0x00000064),
    (0x0000000A, 0x0000FFFF),
    (0x0000000A, 0x00010000),
    (0x0000000A, 0x00012345),
    (0x0000000A, 0x40000000),
    (0x0000000A, 0x7FFFFFFF),
    (0x0000000A, 0x80000000),
    (0x0000000A, 0x80000001),
    (0x0000000A, 0xFFFEDCBB),
    (0x0000000A, 0xFFFFFF9C),
    (0x0000000A, 0xFFFFFFF6),
    (0x0000000A, 0xFFFFFFF9),
    (0x0000000A, 0xFFFFFFFE),
    (0x0000000A, 0xFFFFFFFF),
    (0x00000064, 0x00000001),
    (0x00000064, 0x00000002),
    (0x00000064, 0x00000007),
    (0x00000064, 0x0000000A),
    (0x00000064, 0x00000064),
    (0x00000064, 0x0000FFFF),
    (0x00000064, 0x00010000),
    (0x00000064, 0x00012345),
    (0x00000064, 0x40000000),
    (0x00000064, 0x7FFFFFFF),
    (0x00000064, 0x80000000),
    (0x00000064, 0x80000001),
    (0x00000064, 0xFFFEDCBB),
    (0x00000064, 0xFFFFFF9C),
    (0x00000064, 0xFFFFFFF6),
    (0x00000064, 0xFFFFFFF9),
    (0x00000064, 0xFFFFFFFE),
    (0x00000064, 0xFFFFFFFF),
    (0x0000FFFF, 0x00000001),
    (0x0000FFFF, 0x00000002),
    (0x0000FFFF, 0x00000007),
    (0x0000FFFF, 0x0000000A),
    (0x0000FFFF, 0x00000064),
    (0x0000FFFF, 0x0000FFFF),
    (0x0000FFFF, 0x00010000),
    (0x0000FFFF, 0x00012345),
    (0x0000FFFF, 0x40000000),
    (0x0000FFFF, 0x7FFFFFFF),
    (0x0000FFFF, 0x80000000),
    (0x0000FFFF, 0x80000001),
    (0x0000FFFF, 0xFFFEDCBB),
    (0x0000FFFF, 0xFFFFFF9C),
    (0x0000FFFF, 0xFFFFFFF6),
    (0x0000FFFF, 0xFFFFFFF9),
    (0x0000FFFF, 0xFFFFFFFE),
    (0x0000FFFF, 0xFFFFFFFF),
    (0x00010000, 0x00000001),
    (0x00010000, 0x00000002),
    (0x00010000, 0x00000007),
    (0x00010000, 0x0000000A),
    (0x00010000, 0x00000064),
    (0x00010000, 0x0000FFFF),
    (0x00010000, 0x00010000),
    (0x00010000, 0x00012345),
    (0x00010000, 0x40000000),
    (0x00010000, 0x7FFFFFFF),
    (0x00010000, 0x80000000),
    (0x00010000, 0x80000001),
    (0x00010000, 0xFFFEDCBB),
    (0x00010000, 0xFFFFFF9C),
    (0x00010000, 0xFFFFFFF6),
    (0x00010000, 0xFFFFFFF9),
    (0x00010000, 0xFFFFFFFE),
    (0x00010000, 0xFFFFFFFF),
    (0x00012345, 0x00000001),
    (0x00012345, 0x00000002),
    (0x00012345, 0x00000007),
    (0x00012345, 0x0000000A),
    (0x00012345, 0x00000064),
    (0x00012345, 0x0000FFFF),
    (0x00012345, 0x00010000),
    (0x00012345, 0x00012345),
    (0x00012345, 0x40000000),
    (0x00012345, 0x7FFFFFFF),
    (0x00012345, 0x80000000),
    (0x00012345, 0x80000001),
    (0x00012345, 0xFFFEDCBB),
    (0x00012345, 0xFFFFFF9C),
    (0x00012345, 0xFFFFFFF6),
    (0x00012345, 0xFFFFFFF9),
    (0x00012345, 0xFFFFFFFE),
    (0x00012345, 0xFFFFFFFF),
    (0x40000000, 0x00000001),
    (0x40000000, 0x00000002),
    (0x40000000, 0x00000007),
    (0x40000000, 0x0000000A),
    (0x40000000, 0x00000064),
    (0x40000000, 0x0000FFFF),
    (0x40000000, 0x00010000),
    (0x40000000, 0x00012345),
    (0x40000000, 0x40000000),
    (0x40000000, 0x7FFFFFFF),
    (0x40000000, 0x80000000),
    (0x40000000, 0x80000001),
    (0x40000000, 0xFFFEDCBB),
    (0x40000000, 0xFFFFFF9C),
    (0x40000000, 0xFFFFFFF6),
    (0x40000000, 0xFFFFFFF9),
    (0x40000000, 0xFFFFFFFE),
    (0x40000000, 0xFFFFFFFF),
    (0x7FFFFFFF, 0x00000001),
    (0x7FFFFFFF, 0x00000002),
    (0x7FFFFFFF, 0x00000007),
    (0x7FFFFFFF, 0x0000000A),
    (0x7FFFFFFF, 0x00000064),
    (0x7FFFFFFF, 0x0000FFFF),
    (0x7FFFFFFF, 0x00010000),
    (0x7FFFFFFF, 0x00012345),
    (0x7FFFFFFF, 0x40000000),
    (0x7FFFFFFF, 0x7FFFFFFF),
    (0x7FFFFFFF, 0x80000000),
    (0x7FFFFFFF, 0x80000001),
    (0x7FFFFFFF, 0xFFFEDCBB),
    (0x7FFFFFFF, 0xFFFFFF9C),
    (0x7FFFFFFF, 0xFFFFFFF6),
    (0x7FFFFFFF, 0xFFFFFFF9),
    (0x7FFFFFFF, 0xFFFFFFFE),
    (0x7FFFFFFF, 0xFFFFFFFF),
    (0x80000000, 0x00000001),
    (0x80000000, 0x00000002),
    (0x80000000, 0x00000007),
    (0x80000000, 0x0000000A),
    (0x80000000, 0x00000064),
    (0x80000000, 0x0000FFFF),
    (0x80000000, 0x00010000),
    (0x80000000, 0x00012345),
    (0x80000000, 0x40000000),
    (0x80000000, 0x7FFFFFFF),
    (0x80000000, 0x80000000),
    (0x80000000, 0x80000001),
    (0x80000000, 0xFFFEDCBB),
    (0x80000000, 0xFFFFFF9C),
    (0x80000000, 0xFFFFFFF6),
    (0x80000000, 0xFFFFFFF9),
    (0x80000000, 0xFFFFFFFE),
    (0x80000000, 0xFFFFFFFF),
    (0x80000001, 0x00000001),
    (0x80000001, 0x00000002),
    (0x80000001, 0x00000007),
    (0x80000001, 0x0000000A),
    (0x80000001, 0x00000064),
    (0x80000001, 0x0000FFFF),
    (0x80000001, 0x00010000),
    (0x80000001, 0x00012345),
    (0x80000001, 0x40000000),
    (0x80000001, 0x7FFFFFFF),
    (0x80000001, 0x80000000),
    (0x80000001, 0x80000001),
    (0x80000001, 0xFFFEDCBB),
    (0x80000001, 0xFFFFFF9C),
    (0x80000001, 0xFFFFFFF6),
    (0x80000001, 0xFFFFFFF9),
    (0x80000001, 0xFFFFFFFE),
    (0x80000001, 0xFFFFFFFF),
    (0xFFFEDCBB, 0x00000001),
    (0xFFFEDCBB, 0x00000002),
    (0xFFFEDCBB, 0x00000007),
    (0xFFFEDCBB, 0x0000000A),
    (0xFFFEDCBB, 0x00000064),
    (0xFFFEDCBB, 0x0000FFFF),
    (0xFFFEDCBB, 0x00010000),
    (0xFFFEDCBB, 0x00012345),
    (0xFFFEDCBB, 0x40000000),
    (0xFFFEDCBB, 0x7FFFFFFF),
    (0xFFFEDCBB, 0x80000000),
    (0xFFFEDCBB, 0x80000001),
    (0xFFFEDCBB, 0xFFFEDCBB),
    (0xFFFEDCBB, 0xFFFFFF9C),
    (0xFFFEDCBB, 0xFFFFFFF6),
    (0xFFFEDCBB, 0xFFFFFFF9),
    (0xFFFEDCBB, 0xFFFFFFFE),
    (0xFFFEDCBB, 0xFFFFFFFF),
    (0xFFFFFF9C, 0x00000001),
    (0xFFFFFF9C, 0x00000002),
    (0xFFFFFF9C, 0x00000007),
    (0xFFFFFF9C, 0x0000000A),
    (0xFFFFFF9C, 0x00000064),
    (0xFFFFFF9C, 0x0000FFFF),
    (0xFFFFFF9C, 0x00010000),
    (0xFFFFFF9C, 0x00012345),
    (0xFFFFFF9C, 0x40000000),
    (0xFFFFFF9C, 0x7FFFFFFF),
    (0xFFFFFF9C, 0x80000000),
    (0xFFFFFF9C, 0x80000001),
    (0xFFFFFF9C, 0xFFFEDCBB),
    (0xFFFFFF9C, 0xFFFFFF9C),
    (0xFFFFFF9C, 0xFFFFFFF6),
    (0xFFFFFF9C, 0xFFFFFFF9),
    (0xFFFFFF9C, 0xFFFFFFFE),
    (0xFFFFFF9C, 0xFFFFFFFF),
    (0xFFFFFFF6, 0x00000001),
    (0xFFFFFFF6, 0x00000002),
    (0xFFFFFFF6, 0x00000007),
    (0xFFFFFFF6, 0x0000000A),
    (0xFFFFFFF6, 0x00000064),
    (0xFFFFFFF6, 0x0000FFFF),
    (0xFFFFFFF6, 0x00010000),
    (0xFFFFFFF6, 0x00012345),
    (0xFFFFFFF6, 0x40000000),
    (0xFFFFFFF6, 0x7FFFFFFF),
    (0xFFFFFFF6, 0x80000000),
    (0xFFFFFFF6, 0x80000001),
    (0xFFFFFFF6, 0xFFFEDCBB),
    (0xFFFFFFF6, 0xFFFFFF9C),
    (0xFFFFFFF6, 0xFFFFFFF6),
    (0xFFFFFFF6, 0xFFFFFFF9),
    (0xFFFFFFF6, 0xFFFFFFFE),
    (0xFFFFFFF6, 0xFFFFFFFF),
    (0xFFFFFFF9, 0x00000001),
    (0xFFFFFFF9, 0x00000002),
    (0xFFFFFFF9, 0x00000007),
    (0xFFFFFFF9, 0x0000000A),
    (0xFFFFFFF9, 0x00000064),
    (0xFFFFFFF9, 0x0000FFFF),
    (0xFFFFFFF9, 0x00010000),
    (0xFFFFFFF9, 0x00012345),
    (0xFFFFFFF9, 0x40000000),
    (0xFFFFFFF9, 0x7FFFFFFF),
    (0xFFFFFFF9, 0x80000000),
    (0xFFFFFFF9, 0x80000001),
    (0xFFFFFFF9, 0xFFFEDCBB),
    (0xFFFFFFF9, 0xFFFFFF9C),
    (0xFFFFFFF9, 0xFFFFFFF6),
    (0xFFFFFFF9, 0xFFFFFFF9),
    (0xFFFFFFF9, 0xFFFFFFFE),
    (0xFFFFFFF9, 0xFFFFFFFF),
    (0xFFFFFFFE, 0x00000001),
    (0xFFFFFFFE, 0x00000002),
    (0xFFFFFFFE, 0x00000007),
    (0xFFFFFFFE, 0x0000000A),
    (0xFFFFFFFE, 0x00000064),
    (0xFFFFFFFE, 0x0000FFFF),
    (0xFFFFFFFE, 0x00010000),
    (0xFFFFFFFE, 0x00012345),
    (0xFFFFFFFE, 0x40000000),
    (0xFFFFFFFE, 0x7FFFFFFF),
    (0xFFFFFFFE, 0x80000000),
    (0xFFFFFFFE, 0x80000001),
    (0xFFFFFFFE, 0xFFFEDCBB),
    (0xFFFFFFFE, 0xFFFFFF9C),
    (0xFFFFFFFE, 0xFFFFFFF6),
    (0xFFFFFFFE, 0xFFFFFFF9),
    (0xFFFFFFFE, 0xFFFFFFFE),
    (0xFFFFFFFE, 0xFFFFFFFF),
    (0xFFFFFFFF, 0x00000000),
    (0xFFFFFFFF, 0x00000001),
    (0xFFFFFFFF, 0x00000002),
    (0xFFFFFFFF, 0x00000007),
    (0xFFFFFFFF, 0x0000000A),
    (0xFFFFFFFF, 0x00000064),
    (0xFFFFFFFF, 0x0000FFFF),
    (0xFFFFFFFF, 0x00010000),
    (0xFFFFFFFF, 0x00012345),
    (0xFFFFFFFF, 0x40000000),
    (0xFFFFFFFF, 0x7FFFFFFF),
    (0xFFFFFFFF, 0x80000000),
    (0xFFFFFFFF, 0x80000001),
    (0xFFFFFFFF, 0xFFFEDCBB),
    (0xFFFFFFFF, 0xFFFFFF9C),
    (0xFFFFFFFF, 0xFFFFFFF6),
    (0xFFFFFFFF, 0xFFFFFFF9),
    (0xFFFFFFFF, 0xFFFFFFFE),
    (0xFFFFFFFF, 0xFFFFFFFF),
];

/// Retail Div semantics computed with Rust-native i32 arithmetic
/// (truncation toward zero), independent of gba-core's svc_div.
fn retail_div(a: u32, b: u32) -> (u32, u32) {
    let (ai, bi) = (a as i32, b as i32);
    if bi == 0 {
        // emibios div.s `.div_q01` pins, verified against the SWITESTS ROM
        // zero[] table (tests/math/swi_div_test.zig) and retail: |Number| <= 1
        // returns (r0 = sign-applied 1, r1 = Number); |Number| >= 2 hangs
        // (.div_freeze) -- the BIOS-less bridge leaves r0/r1 unchanged there
        // (documented deviation, see cpu.rs svc_div). The previous reference
        // here shared svc_div's old "b == 0 -> unchanged" simplification, which
        // made this parity test circular and masked the divide-by-zero bug.
        if ai.unsigned_abs() <= 1 {
            return (if ai < 0 { 0xFFFF_FFFF } else { 1 }, ai as u32);
        }
        return (a, b);
    }
    if ai == i32::MIN && bi == -1 {
        // Overflow wrap (C++ reference svcDiv / emibios divider).
        return (0x8000_0000, 0);
    }
    ((ai / bi) as u32, (ai % bi) as u32)
}

#[test]
fn svc_div_matches_switests_rom_suite() {
    let mut fails = 0;
    for &(a, b) in ROM_VECS {
        let mut cpu = Cpu::default();
        cpu.r[0] = a;
        cpu.r[1] = b;
        cpu.r[3] = 0xCAFE_0000; // sentinel: Div must not touch r3
        cpu.svc_div();
        let (eq, er) = retail_div(a, b);
        if cpu.r[0] != eq || cpu.r[1] != er {
            fails += 1;
            eprintln!(
                "vec ({a:08x}, {b:08x}): q={:08x} (exp {:08x}) r={:08x} (exp {:08x})",
                cpu.r[0], eq, cpu.r[1], er
            );
        }
    }
    assert_eq!(
        fails,
        0,
        "svc_div deviates from the SWITESTS ROM suite on {fails} of {} vector(s)",
        ROM_VECS.len()
    );
}

#[test]
fn rom_vector_table_is_complete() {
    // Guard against accidental trimming of the extracted table.
    assert!(
        ROM_VECS.len() >= 346,
        "vector table shrank: {} < 346",
        ROM_VECS.len()
    );
    // The ROM's overflow subtest must be present.
    assert!(
        ROM_VECS.contains(&(0x8000_0000, 0xFFFF_FFFF)),
        "MIN / -1 missing"
    );
    // The ROM's zero-divisor subtest must be present.
    assert!(
        ROM_VECS.contains(&(0x0000_0000, 0x0000_0000)),
        "0 / 0 missing"
    );
    assert!(
        ROM_VECS.contains(&(0xFFFF_FFFF, 0x0000_0000)),
        "-1 / 0 missing"
    );
    // Spot-check the curated cross-product corners.
    assert!(
        ROM_VECS.contains(&(0x7FFF_FFFF, 0xFFFF_FFFF)),
        "MAX32 / -1 missing"
    );
    assert!(
        ROM_VECS.contains(&(0x0001_2345, 0x0001_2345)),
        "0x12345 / 0x12345 missing"
    );
}
