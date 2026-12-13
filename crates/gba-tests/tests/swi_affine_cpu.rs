//! CPU-level parity gate for the native affine-matrix SWIs
//! (gba-core swi.rs `svc_bg_affine_set` / `svc_obj_affine_set`),
//! independent of any ROM.
//!
//! Vectors are ported 1:1 from the emibios Zig test-suite
//! (`emibios-src/tests/math/swi_bg_affine_set_test.zig`,
//! `swi_obj_affine_set_test.zig`). The sine LUT is additionally
//! cross-checked against an independent f64 reference (the same
//! formula the emibios generator uses) -- a typo in the 256-entry
//! literal would be caught here.

use gba_core::bus::MemBus;
use gba_core::cpu::Cpu;
use gba_tests::testbus::{TestBus, EWRAM_BASE};

const SRC: u32 = EWRAM_BASE + 0x1000;
const DST: u32 = EWRAM_BASE + 0x2000;

fn w16(b: &mut TestBus, a: u32, v: i16) {
    b.write16(a, v as u16, 0);
}
fn r16(b: &mut TestBus, a: u32) -> i16 {
    b.read16(a, 0, false) as i16
}
fn w32(b: &mut TestBus, a: u32, v: i32) {
    b.write32(a, v as u32, 0);
}
fn r32(b: &mut TestBus, a: u32) -> i32 {
    b.read32(a, 0, false) as i32
}

/// Pack an ObjAffineSource (8 B): s16 sx, s16 sy, u16 theta (ang<<8), pad.
fn obj_src(b: &mut TestBus, addr: u32, sx: i16, sy: i16, ang: u8) {
    w16(b, addr, sx);
    w16(b, addr + 2, sy);
    w16(b, addr + 4, ((ang as u16) << 8) as i16);
    w16(b, addr + 6, 0);
}

/// Pack a BgAffineSource (20 B): s32 cx, s32 cy, s16 dispx, s16 dispy,
/// s16 sx, s16 sy, u16 theta (ang<<8), pad.
/// Source params packed by `bg_src` (everything after cx/cy).
#[derive(Clone, Copy)]
struct AffineSrc {
    dispx: i16,
    dispy: i16,
    sx: i16,
    sy: i16,
    ang: u8,
}

fn bg_src(b: &mut TestBus, addr: u32, cx: i32, cy: i32, p: AffineSrc) {
    w32(b, addr, cx);
    w32(b, addr + 4, cy);
    w16(b, addr + 8, p.dispx);
    w16(b, addr + 10, p.dispy);
    w16(b, addr + 12, p.sx);
    w16(b, addr + 14, p.sy);
    w16(b, addr + 16, ((p.ang as u16) << 8) as i16);
    w16(b, addr + 18, 0);
}

/// Read a matrix at `stride` bytes between params (ObjAffine layout).
fn mat_at(b: &mut TestBus, addr: u32, stride: u32) -> [i16; 4] {
    [
        b.read16(addr, 0, false) as i16,
        b.read16(addr.wrapping_add(stride), 0, false) as i16,
        b.read16(addr.wrapping_add(2 * stride), 0, false) as i16,
        b.read16(addr.wrapping_add(3 * stride), 0, false) as i16,
    ]
}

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

/// Cardinal angles from swi_obj_affine_set_test.zig (sx = sy = 0x100).
const OBJ_CARDINAL: &[(u8, [i16; 4])] = &[
    (0x00, [0x100, 0, 0, 0x100]),      // identity
    (0x20, [0xb5, -0xb5, 0xb5, 0xb5]), // 45 deg
    (0x40, [0, -0x100, 0x100, 0]),     // 90 deg
    (0x80, [-0x100, 0, 0, -0x100]),    // 180 deg
    (0xc0, [0, 0x100, -0x100, 0]),     // 270 deg
];

#[test]
fn obj_affine_cardinal_angles() {
    let fails = on_big_stack(|| {
        let mut bus = TestBus::new();
        let mut fails = 0;
        for &(ang, want) in OBJ_CARDINAL.iter() {
            bus.ewram = [0; 0x40000];
            obj_src(&mut bus, SRC, 0x100, 0x100, ang);
            let mut cpu = Cpu::default();
            cpu.r[0] = SRC;
            cpu.r[1] = DST;
            cpu.r[2] = 1;
            cpu.r[3] = 2;
            cpu.svc_obj_affine_set(&mut bus);
            let got = mat_at(&mut bus, DST, 2);
            for k in 0..4 {
                if got[k] != want[k] {
                    fails += 1;
                    eprintln!(
                        "objaffine ang {ang:#x} p{k}: got {} want {}",
                        got[k], want[k]
                    );
                }
            }
            // Pointer returns: r0 = src + 8, r1 = dst + 4*offset, r3 untouched.
            if cpu.r[0] != SRC + 8 || cpu.r[1] != DST + 8 || cpu.r[3] != 2 {
                fails += 1;
                eprintln!(
                    "objaffine ang {ang:#x} ptrs: r0={:08x} r1={:08x} r3={:08x}",
                    cpu.r[0], cpu.r[1], cpu.r[3]
                );
            }
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} objaffine cardinal deviation(s)");
}

#[test]
fn obj_affine_structure_full_circle() {
    // swi_obj_affine_set_test.zig structure: equal scales -> scaled
    // rotation (pa == pd, pb + pc == 0) over all 64 quarter-turn angles.
    let fails = on_big_stack(|| {
        let mut bus = TestBus::new();
        let mut fails = 0;
        for i in 0..64u32 {
            bus.ewram = [0; 0x40000];
            obj_src(&mut bus, SRC, 0x100, 0x100, (i * 4) as u8);
            let mut cpu = Cpu::default();
            cpu.r[0] = SRC;
            cpu.r[1] = DST;
            cpu.r[2] = 1;
            cpu.r[3] = 2;
            cpu.svc_obj_affine_set(&mut bus);
            let m = mat_at(&mut bus, DST, 2);
            if m[0] != m[3] || m[1].wrapping_add(m[2]) != 0 {
                fails += 1;
                eprintln!(
                    "objaffine ang {}: pa={} pb={} pc={} pd={}",
                    i * 4,
                    m[0],
                    m[1],
                    m[2],
                    m[3]
                );
            }
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} objaffine structure deviation(s)");
}

#[test]
fn obj_affine_stride_2_vs_8() {
    // swi_obj_affine_set_test.zig strides: OAM stride (8) stores the
    // params at +0/+8/+16/+24 -- same matrix as stride 2.
    let fails = on_big_stack(|| {
        let mut bus = TestBus::new();
        bus.ewram = [0; 0x40000];
        obj_src(&mut bus, SRC, 0x100, 0x80, 0x30);
        let mut cpu = Cpu::default();
        cpu.r[0] = SRC;
        cpu.r[1] = DST;
        cpu.r[2] = 1;
        cpu.r[3] = 2;
        cpu.svc_obj_affine_set(&mut bus);
        let m2 = mat_at(&mut bus, DST, 2);
        bus.ewram = [0; 0x40000];
        obj_src(&mut bus, SRC, 0x100, 0x80, 0x30);
        let mut cpu = Cpu::default();
        cpu.r[0] = SRC;
        cpu.r[1] = DST;
        cpu.r[2] = 1;
        cpu.r[3] = 8;
        cpu.svc_obj_affine_set(&mut bus);
        let m8 = mat_at(&mut bus, DST, 8);
        let mut fails = 0;
        for k in 0..4 {
            if m2[k] != m8[k] {
                fails += 1;
                eprintln!("objaffine stride p{k}: {}/{} differ", m2[k], m8[k]);
            }
        }
        // r1 = dst + 4*offset*count = DST + 32 for stride 8.
        if cpu.r[1] != DST + 32 {
            fails += 1;
            eprintln!(
                "objaffine stride-8 r1={:08x} want {:08x}",
                cpu.r[1],
                DST + 32
            );
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} objaffine stride deviation(s)");
}

#[test]
fn obj_affine_count_zero_noop() {
    let fails = on_big_stack(|| {
        let mut bus = TestBus::new();
        bus.ewram = [0; 0x40000];
        obj_src(&mut bus, SRC, 0x100, 0x100, 0x30);
        // Pre-fill dest with a sentinel to prove nothing is written.
        for i in 0..8u32 {
            w16(&mut bus, DST + 2 * i, 0x5A55);
        }
        let mut cpu = Cpu::default();
        cpu.r[0] = SRC;
        cpu.r[1] = DST;
        cpu.r[2] = 0;
        cpu.r[3] = 2;
        cpu.svc_obj_affine_set(&mut bus);
        let mut fails = 0;
        for i in 0..8u32 {
            if r16(&mut bus, DST + 2 * i) != 0x5A55 {
                fails += 1;
                eprintln!("objaffine count0: dest[{i}] written");
            }
        }
        if cpu.r[0] != SRC || cpu.r[1] != DST || cpu.r[3] != 2 {
            fails += 1;
            eprintln!("objaffine count0: regs moved");
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} objaffine count0 deviation(s)");
}

/// Reference matrices from swi_bg_affine_set_test.zig.
struct BgRef {
    cx: i32,
    cy: i32,
    dispx: i16,
    dispy: i16,
    sx: i16,
    sy: i16,
    ang: u8,
    pa: i16,
    pb: i16,
    pc: i16,
    pd: i16,
}

const BG_REFS: &[BgRef] = &[
    BgRef {
        cx: 0x1_0000,
        cy: 0x1_0000,
        dispx: 120,
        dispy: 80,
        sx: 0x100,
        sy: 0x100,
        ang: 0x00,
        pa: 0x100,
        pb: 0,
        pc: 0,
        pd: 0x100,
    },
    BgRef {
        cx: 0x1_0000,
        cy: 0x1_0000,
        dispx: 120,
        dispy: 80,
        sx: 0x100,
        sy: 0x100,
        ang: 0x40,
        pa: 0,
        pb: -0x100,
        pc: 0x100,
        pd: 0,
    },
    BgRef {
        cx: -0x8000,
        cy: 0x2_0000,
        dispx: 120,
        dispy: 80,
        sx: 0x200,
        sy: 0x80,
        ang: 0x80,
        pa: -0x200,
        pb: 0,
        pc: 0,
        pd: -0x80,
    },
];

#[test]
fn bg_affine_matrix_and_start() {
    let fails = on_big_stack(|| {
        let mut bus = TestBus::new();
        let mut fails = 0;
        for (i, c) in BG_REFS.iter().enumerate() {
            bus.ewram = [0; 0x40000];
            bg_src(
                &mut bus,
                SRC,
                c.cx,
                c.cy,
                AffineSrc {
                    dispx: c.dispx,
                    dispy: c.dispy,
                    sx: c.sx,
                    sy: c.sy,
                    ang: c.ang,
                },
            );
            let mut cpu = Cpu::default();
            cpu.r[0] = SRC;
            cpu.r[1] = DST;
            cpu.r[2] = 1;
            cpu.svc_bg_affine_set(&mut bus);
            // Matrix params.
            let got = [
                r16(&mut bus, DST),
                r16(&mut bus, DST + 2),
                r16(&mut bus, DST + 4),
                r16(&mut bus, DST + 6),
            ];
            let want = [c.pa, c.pb, c.pc, c.pd];
            for k in 0..4 {
                if got[k] != want[k] {
                    fails += 1;
                    eprintln!("bgaffine ref[{i}] p{k}: got {} want {}", got[k], want[k]);
                }
            }
            // Start coords: exact math from the STORED (s16) matrix.
            let want_dx =
                c.cx.wrapping_sub(got[0] as i32 * c.dispx as i32)
                    .wrapping_sub(got[1] as i32 * c.dispy as i32);
            let want_dy =
                c.cy.wrapping_sub(got[2] as i32 * c.dispx as i32)
                    .wrapping_sub(got[3] as i32 * c.dispy as i32);
            let dx = r32(&mut bus, DST + 8);
            let dy = r32(&mut bus, DST + 12);
            if dx != want_dx || dy != want_dy {
                fails += 1;
                eprintln!("bgaffine ref[{i}] start: got ({dx},{dy}) want ({want_dx},{want_dy})");
            }
            // r3 residue = last Pa; r0/r1 past the last slot.
            if cpu.r[3] != c.pa as u32 {
                fails += 1;
                eprintln!(
                    "bgaffine ref[{i}] r3={:08x} want {:08x}",
                    cpu.r[3], c.pa as u32
                );
            }
            if cpu.r[0] != SRC + 20 || cpu.r[1] != DST + 16 {
                fails += 1;
                eprintln!(
                    "bgaffine ref[{i}] ptrs r0={:08x} r1={:08x}",
                    cpu.r[0], cpu.r[1]
                );
            }
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} bgaffine reference deviation(s)");
}

#[test]
fn bg_affine_slots_one_call() {
    // swi_bg_affine_set_test.zig slots: three sources in one call
    // (r2 = 3), equal scales -> scaled rotation + exact start per slot.
    let slots: [(i32, i32, i16, i16, i16, i16, u8); 3] = [
        (0x1_0000, 0x8000, 120, 80, 0x100, 0x100, 0x10),
        (-0x4000, 0x2_0000, 60, 90, 0x80, 0x80, 0x55),
        (0x3_0000, 0, 0, 100, 0x200, 0x200, 0xA0),
    ];
    let fails = on_big_stack(move || {
        let mut bus = TestBus::new();
        bus.ewram = [0; 0x40000];
        for (i, s) in slots.iter().enumerate() {
            bg_src(
                &mut bus,
                SRC + 20 * i as u32,
                s.0,
                s.1,
                AffineSrc {
                    dispx: s.2,
                    dispy: s.3,
                    sx: s.4,
                    sy: s.5,
                    ang: s.6,
                },
            );
        }
        let mut cpu = Cpu::default();
        cpu.r[0] = SRC;
        cpu.r[1] = DST;
        cpu.r[2] = 3;
        cpu.svc_bg_affine_set(&mut bus);
        let mut fails = 0;
        for (i, s) in slots.iter().enumerate() {
            let d = DST + 16 * i as u32;
            let pa = r16(&mut bus, d);
            let pb = r16(&mut bus, d.wrapping_add(2));
            let pc = r16(&mut bus, d.wrapping_add(4));
            let pd = r16(&mut bus, d.wrapping_add(6));
            if pa != pd || pb.wrapping_add(pc) != 0 {
                fails += 1;
                eprintln!("bgaffine slot {i}: pa={pa} pb={pb} pc={pc} pd={pd}");
            }
            let want_dx =
                s.0.wrapping_sub(pa as i32 * s.2 as i32)
                    .wrapping_sub(pb as i32 * s.3 as i32);
            let want_dy =
                s.1.wrapping_sub(pc as i32 * s.2 as i32)
                    .wrapping_sub(pd as i32 * s.3 as i32);
            let dx = r32(&mut bus, d.wrapping_add(8));
            let dy = r32(&mut bus, d.wrapping_add(12));
            if dx != want_dx || dy != want_dy {
                fails += 1;
                eprintln!("bgaffine slot {i} start: got ({dx},{dy}) want ({want_dx},{want_dy})");
            }
        }
        // r3 = last slot's Pa; r0/r1 past the last slot.
        if cpu.r[3] != r16(&mut bus, DST + 32) as u32 {
            fails += 1;
            eprintln!("bgaffine slots r3 mismatch");
        }
        if cpu.r[0] != SRC + 60 || cpu.r[1] != DST + 48 {
            fails += 1;
            eprintln!(
                "bgaffine slots ptrs r0={:08x} r1={:08x}",
                cpu.r[0], cpu.r[1]
            );
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} bgaffine slot deviation(s)");
}

#[test]
fn bg_affine_count_zero_noop() {
    let fails = on_big_stack(|| {
        let mut bus = TestBus::new();
        bus.ewram = [0; 0x40000];
        bg_src(
            &mut bus,
            SRC,
            0x1_0000,
            0x1_0000,
            AffineSrc {
                dispx: 120,
                dispy: 80,
                sx: 0x100,
                sy: 0x100,
                ang: 0x30,
            },
        );
        for i in 0..8u32 {
            w32(&mut bus, DST + 4 * i, 0x5A5A_5A55);
        }
        let mut cpu = Cpu::default();
        cpu.r[0] = SRC;
        cpu.r[1] = DST;
        cpu.r[2] = 0;
        cpu.r[3] = 0xDEAD;
        cpu.svc_bg_affine_set(&mut bus);
        let mut fails = 0;
        for i in 0..8u32 {
            if r32(&mut bus, DST + 4 * i) != 0x5A5A_5A55 {
                fails += 1;
                eprintln!("bgaffine count0: dest[{i}] written");
            }
        }
        if cpu.r[0] != SRC || cpu.r[1] != DST || cpu.r[3] != 0xDEAD {
            fails += 1;
            eprintln!("bgaffine count0: regs moved");
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} bgaffine count0 deviation(s)");
}

#[test]
fn sine_lut_matches_float_reference() {
    // Typo guard for the 256-entry literal: independent f64 reference
    // (same formula as emibios tools/gen/sine_lut.zig). The only
    // exact-integer angles are n = 0/64/128/192 (sin = 0, +-1); every
    // other entry is >= 1e-3 away from an integer, so double-precision
    // truncation cannot flip.
    let mut fails = 0;
    for n in 0..256usize {
        let x = 2.0 * std::f64::consts::PI * n as f64 / 256.0;
        let want = (16384.0 * x.sin()) as i32; // trunc toward zero
        if gba_core::swi::SINE_LUT[n] as i32 != want {
            fails += 1;
            eprintln!(
                "sine_lut[{n}]: got {} want {want}",
                gba_core::swi::SINE_LUT[n]
            );
        }
    }
    assert_eq!(fails, 0, "{fails} sine LUT entry/entries deviate");
}

#[test]
fn svc_call_routes_the_affine_family() {
    let fails = on_big_stack(|| {
        let mut bus = TestBus::new();
        bus.ewram = [0; 0x40000];
        let mut fails = 0;
        // 0x0F ObjAffineSet: ang 0, sx=sy=0x100 -> identity 0x100
        obj_src(&mut bus, SRC, 0x100, 0x100, 0x00);
        let mut cpu = Cpu::default();
        cpu.r[0] = SRC;
        cpu.r[1] = DST;
        cpu.r[2] = 1;
        cpu.r[3] = 2;
        cpu.svc_call(0x0F, &mut bus);
        if r16(&mut bus, DST) != 0x100 || r16(&mut bus, DST + 6) != 0x100 {
            fails += 1;
            eprintln!("svc_call 0x0F identity broken");
        }
        // 0x0E BgAffineSet: ref[0] -> pa = 0x100
        bus.ewram = [0; 0x40000];
        bg_src(
            &mut bus,
            SRC,
            0x1_0000,
            0x1_0000,
            AffineSrc {
                dispx: 120,
                dispy: 80,
                sx: 0x100,
                sy: 0x100,
                ang: 0x00,
            },
        );
        let mut cpu = Cpu::default();
        cpu.r[0] = SRC;
        cpu.r[1] = DST;
        cpu.r[2] = 1;
        cpu.svc_call(0x0E, &mut bus);
        if r16(&mut bus, DST) != 0x100 {
            fails += 1;
            eprintln!("svc_call 0x0E pa broken");
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} affine dispatch deviation(s)");
}
