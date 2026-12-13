//! CPU-level parity gate for the native math SWI family
//! (gba-core swi.rs `svc_div_arm` / `svc_sqrt` / `svc_arc_tan` /
//! `svc_arc_tan2`), independent of any ROM.
//!
//! Vectors are ported 1:1 from the emibios Zig test-suite
//! (`emibios-src/tests/math/swi_div_arm_test.zig`, `swi_sqrt_test.zig`,
//! `swi_arc_tan_test.zig`, `swi_arc_tan2_test.zig`) -- the ground truth
//! the SWITESTS ROM checks against -- plus the retail-semantics
//! cross-check. Expectations are recomputed with an INDEPENDENT
//! reference (u64 magnitude division / u64 binary-search sqrt), never
//! with the implementation's own operations.

use gba_core::bus::MemBus;
use gba_core::cpu::Cpu;

/// Sweep operand set from swi_div_arm_test.zig / swi_div_test.zig.
const VALS: [i32; 15] = [
    0,
    1,
    -1,
    2,
    -2,
    7,
    -7,
    100,
    -100,
    0x1_2345,
    -0x1_2345,
    0x4000_0000,
    0x7FFF_FFFF,
    i32::MIN,
    i32::MIN + 1,
];

/// Truncating divide computed from u64 magnitudes (independent of the
/// implementation's i32 wrapping_div path).
fn trunc_ref(num: i32, den: i32) -> i32 {
    if den == 0 {
        panic!("div by zero must be filtered by the caller");
    }
    if num == i32::MIN && den == -1 {
        return i32::MIN; // sentinel-hardware wrap, matches svc_div
    }
    let mag = num.unsigned_abs() as u64 / den.unsigned_abs() as u64;
    if (num < 0) != (den < 0) {
        (mag as i32).wrapping_neg()
    } else {
        mag as i32
    }
}

/// floor(sqrt(x)) via u64 binary search (independent of the
/// implementation's bit-by-bit restoring algorithm).
fn isqrt_ref(x: u32) -> u32 {
    let mut lo: u64 = 0;
    let mut hi: u64 = 65536; // 65536^2 = 2^32 > u32::MAX
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if mid * mid <= x as u64 {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo as u32
}

/// Runs `body` on a big-stack thread and propagates panics.
fn on_big_stack<T: Send + 'static>(body: impl FnOnce() -> T + Send + 'static) -> T {
    let h = std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(body)
        .expect("spawn big-stack thread");
    match h.join() {
        Ok(v) => v,
        Err(p) => std::panic::resume_unwind(p),
    }
}

#[test]
fn div_arm_sweep_matches_truncating_division() {
    let (cases, fails) = on_big_stack(|| {
        let mut fails = 0;
        let mut cases = 0;
        for &num in VALS.iter() {
            for &den in VALS.iter() {
                // Zig sweep skips den == 0 and (INT_MIN, -1); the
                // latter is covered by the explicit bonus case below.
                if den == 0 || (num == i32::MIN && den == -1) {
                    continue;
                }
                cases += 1;
                let mut cpu = Cpu::default();
                // DivArm entry: r0 = Divisor, r1 = Number (swapped
                // relative to Div) -- mirrors Zig's divArm().
                cpu.r[0] = den as u32;
                cpu.r[1] = num as u32;
                cpu.r[3] = 0xCAFE_0000;
                cpu.svc_div_arm();
                let q = trunc_ref(num, den);
                let rem = num.wrapping_sub(q.wrapping_mul(den));
                let absq = if q < 0 { q.unsigned_abs() } else { q as u32 };
                if cpu.r[0] != q as u32 || cpu.r[1] != rem as u32 || cpu.r[3] != absq {
                    fails += 1;
                    eprintln!(
                        "divarm ({num}, {den}): r0={:08x} (exp {:08x}) r1={:08x} (exp {:08x}) r3={:08x} (exp {:08x})",
                        cpu.r[0],
                        q as u32,
                        cpu.r[1],
                        rem as u32,
                        cpu.r[3],
                        absq
                    );
                }
            }
        }
        // Bonus: the (INT_MIN, -1) wrap the Zig sweep skips.
        {
            let mut cpu = Cpu::default();
            cpu.r[0] = (-1i32) as u32; // den
            cpu.r[1] = i32::MIN as u32; // num
            cpu.svc_div_arm();
            if cpu.r[0] != 0x8000_0000 || cpu.r[1] != 0 || cpu.r[3] != 0x8000_0000 {
                fails += 1;
                eprintln!(
                    "divarm MIN/-1: r0={:08x} r1={:08x} r3={:08x}",
                    cpu.r[0], cpu.r[1], cpu.r[3]
                );
            }
        }
        (cases, fails)
    });
    assert!(cases >= 209, "sweep must cover >= 209 pairs, got {cases}");
    assert_eq!(fails, 0, "{fails} divarm vector(s) failed");
}

#[test]
fn sqrt_sweep_matches_floor_sqrt() {
    let (n, fails) = on_big_stack(|| {
        // Vector list from swi_sqrt_test.zig.
        let mut inputs: Vec<u32> = (0..64).collect();
        for &n in &[100u32, 255, 256, 1000, 0x8000, 0xFFFF] {
            let sq = n * n;
            inputs.push(sq - 1);
            inputs.push(sq);
            inputs.push(sq + 1);
        }
        inputs.extend_from_slice(&[
            0x1_2345,
            0x7FFF_FFFF,
            0x8000_0000,
            0xFFFF_FFFF,
            0xF,
            0x10,
            0x1_0000,
            0x1_0001,
            0x3FFF_FFFF,
            0x4000_0000,
            0x4000_0001,
            0xFFFF_0000,
            0xFFFF_FFFE,
        ]);
        let mut fails = 0;
        for &x in inputs.iter() {
            let mut cpu = Cpu::default();
            cpu.r[0] = x;
            cpu.svc_sqrt();
            let want = isqrt_ref(x);
            if cpu.r[0] != want {
                fails += 1;
                eprintln!("sqrt({x:#x}): got {:08x}, want {want}", cpu.r[0]);
            }
        }
        // n == 0 deterministic residues (emibios sqrt_zero path).
        let mut cpu = Cpu::default();
        cpu.r[0] = 0;
        cpu.svc_sqrt();
        if cpu.r[0] != 0 || cpu.r[1] != 0 || cpu.r[3] != 1 {
            fails += 1;
            eprintln!(
                "sqrt(0) residues: r0={:08x} r1={:08x} r3={:08x} (want 0/0/1)",
                cpu.r[0], cpu.r[1], cpu.r[3]
            );
        }
        (inputs.len(), fails)
    });
    assert_eq!(n, 95, "sqrt sweep must cover 95 inputs");
    assert_eq!(fails, 0, "{fails} sqrt vector(s) failed");
}

/// (tan, angle) reference + out-of-domain breakpoint vectors from
/// swi_arc_tan_test.zig.
const ARCTAN_REFS: &[(i32, u32)] = &[
    (0, 0x0000_0000),
    (0x1000, 0x0000_09FB),
    (0x2000, 0x0000_12E4),
    (0x4000, 0x0000_2000),
    (-0x1000, 0xFFFF_F604),
    (-0x2000, 0xFFFF_ED1C),
    (-0x4000, 0xFFFF_E000),
    // breaks: the polynomial leaves its designed domain past |x| > 0x4000
    (0x3FFF, 0x0000_1FFF),
    (0x4001, 0x0000_1FFF),
    (0x7FFF, 0x0000_16D8),
    (0x8000, 0x0000_16A2),
    (0xBFFF, 0x0000_1F64),
    (0xC000u32 as i32, 0xFFFF_C360),
    (0xC001u32 as i32, 0xFFFF_D550),
    (0xFFFFu32 as i32, 0xFFFF_A2FE),
    (-1, 0xFFFF_FFFF),
];

#[test]
fn arctan_references_and_monotonic_sweep() {
    let (steps, fails) = on_big_stack(|| {
        let mut fails = 0;
        for &(tan, want) in ARCTAN_REFS.iter() {
            let mut cpu = Cpu::default();
            cpu.r[0] = tan as u32;
            cpu.r[2] = 0x5A5A_5A5A; // r2 must survive (emibios contract)
            cpu.svc_arc_tan();
            if cpu.r[0] != want {
                fails += 1;
                eprintln!("arctan({tan:#x}): r0={:08x}, want {want:08x}", cpu.r[0]);
            }
            if cpu.r[2] != 0x5A5A_5A5A {
                fails += 1;
                eprintln!("arctan({tan:#x}): r2 clobbered");
            }
        }
        // Residue contract (emibios arc_tan.s header): r1 = a,
        // r3 = final Horner accumulator b. For x = 0: a = 0,
        // b = 0xa2f9 (last coefficient, since every a*b step is 0).
        let mut cpu = Cpu::default();
        cpu.r[0] = 0;
        cpu.svc_arc_tan();
        if cpu.r[1] != 0 || cpu.r[3] != 0xA2F9 {
            fails += 1;
            eprintln!(
                "arctan(0) residues: r1={:08x} (exp 0) r3={:08x} (exp a2f9)",
                cpu.r[1], cpu.r[3]
            );
        }
        // Monotonicity over the documented useful range
        // (swi_arc_tan_test.zig sweep: -0x4000..0x4000 step 0x100).
        let mut prev = i32::MIN;
        let mut tan = -0x4000i32;
        let mut steps = 0;
        while tan <= 0x4000 {
            let mut cpu = Cpu::default();
            cpu.r[0] = tan as u32;
            cpu.svc_arc_tan();
            let angle = cpu.r[0] as i32;
            if angle <= prev {
                fails += 1;
                eprintln!("arctan({tan:#x}): {angle:#x} does not exceed {prev:#x}");
            }
            prev = angle;
            tan += 0x100;
            steps += 1;
        }
        (steps, fails)
    });
    assert_eq!(steps, 129, "monotonic sweep must cover 129 steps");
    assert_eq!(fails, 0, "{fails} arctan vector(s) failed");
}

/// Cardinal + edge vectors from swi_arc_tan2_test.zig.
const ARCTAN2_CASES: &[(i32, i32, u32)] = &[
    (0x4000, 0, 0x0000),        // +X -> 0 deg
    (0, 0x4000, 0x4000),        // +Y -> 90 deg
    (-0x4000, 0, 0x8000),       // -X -> 180 deg
    (0, -0x4000, 0xC000),       // -Y -> 270 deg
    (0x4000, 0x4000, 0x2000),   // Q1 -> 45 deg
    (-0x4000, 0x4000, 0x6000),  // Q2 -> 135 deg
    (-0x4000, -0x4000, 0xA000), // Q3 -> 225 deg
    (0x4000, -0x4000, 0xE000),  // Q4 -> 315 deg
    (0, 0, 0x0000),             // origin (degenerate)
    (0x7FFF, 1, 0x0000),        // hugging +X
    (1, 0x7FFF, 0x4000),        // hugging +Y
    (0x8000, 0x8000, 0x2000),   // 32-bit positive -> Q1
    (0xC000, 0xC000, 0x2000),
];

#[test]
fn arctan2_cards_edges_and_quadrants() {
    let (qcases, fails) = on_big_stack(|| {
        let mut fails = 0;
        // Cardinal + edge angles; r3 = 0x170 residue on every path.
        for &(x, y, want) in ARCTAN2_CASES.iter() {
            let mut cpu = Cpu::default();
            cpu.r[0] = x as u32;
            cpu.r[1] = y as u32;
            cpu.svc_arc_tan2();
            if cpu.r[0] != want {
                fails += 1;
                eprintln!(
                    "arctan2({x:#x}, {y:#x}): r0={:08x}, want {want:08x}",
                    cpu.r[0]
                );
            }
            if cpu.r[3] != 0x170 {
                fails += 1;
                eprintln!("arctan2({x:#x}, {y:#x}): r3={:08x}, want 0170", cpu.r[3]);
            }
        }
        // Quadrant selection away from the axes (half-open bounds,
        // swi_arc_tan2_test.zig quadrant sweep).
        let mags = [0x1000i32, 0x2000, 0x4000];
        let mut qcases = 0;
        for &sx in &[1i32, -1] {
            for &sy in &[1i32, -1] {
                for &mx in mags.iter() {
                    for &my in mags.iter() {
                        qcases += 1;
                        let x = sx.wrapping_mul(mx);
                        let y = sy.wrapping_mul(my);
                        let mut cpu = Cpu::default();
                        cpu.r[0] = x as u32;
                        cpu.r[1] = y as u32;
                        cpu.svc_arc_tan2();
                        let lo: u32 = if y > 0 {
                            if x > 0 {
                                0x0000
                            } else {
                                0x4000
                            }
                        } else if x < 0 {
                            0x8000
                        } else {
                            0xC000
                        };
                        let got = cpu.r[0];
                        if !(got >= lo && got < lo + 0x4000) {
                            fails += 1;
                            eprintln!("arctan2({x}, {y}): got {got:08x}, want quadrant {lo:08x}");
                        }
                    }
                }
            }
        }
        (qcases, fails)
    });
    assert_eq!(qcases, 36, "quadrant sweep must cover 36 cases");
    assert_eq!(fails, 0, "{fails} arctan2 vector(s) failed");
}

/// Dispatch-level smoke: the SWI numbers reach the right services
/// through Cpu::svc_call (the family is bus-free; NullBus satisfies the
/// trait without being touched).
struct NullBus;
impl MemBus for NullBus {
    fn read32(&mut self, _addr: u32, _pc: u32, _trace: bool) -> u32 {
        0
    }
    fn read16(&mut self, _addr: u32, _pc: u32, _trace: bool) -> u16 {
        0
    }
    fn read8(&mut self, _addr: u32, _pc: u32, _trace: bool) -> u8 {
        0
    }
    fn write32(&mut self, _addr: u32, _val: u32, _pc: u32) {}
    fn write16(&mut self, _addr: u32, _val: u16, _pc: u32) {}
    fn write8(&mut self, _addr: u32, _val: u8, _pc: u32) {}
    fn raise_irq(&mut self, _mask: u16) {}
    fn consume_halt(&mut self) -> bool {
        false
    }
}

#[test]
fn svc_call_routes_the_math_family() {
    on_big_stack(|| {
        let mut bus = NullBus;
        let mut cpu = Cpu::default();
        // 0x07 DivArm: r0 = den = 2, r1 = num = 7 -> q = 3
        cpu.r[0] = 2;
        cpu.r[1] = 7;
        cpu.svc_call(0x07, &mut bus);
        assert_eq!(cpu.r[0], 3, "svc_call 0x07");
        // 0x08 Sqrt: r0 = 16 -> 4
        cpu.r[0] = 16;
        cpu.svc_call(0x08, &mut bus);
        assert_eq!(cpu.r[0], 4, "svc_call 0x08");
        // 0x09 ArcTan: tan = 0x4000 -> 0x2000
        cpu.r[0] = 0x4000;
        cpu.svc_call(0x09, &mut bus);
        assert_eq!(cpu.r[0], 0x2000, "svc_call 0x09");
        // 0x0A ArcTan2: (0x4000, 0) -> 0
        cpu.r[0] = 0x4000;
        cpu.r[1] = 0;
        cpu.svc_call(0x0A, &mut bus);
        assert_eq!(cpu.r[0], 0, "svc_call 0x0A");
    });
}
