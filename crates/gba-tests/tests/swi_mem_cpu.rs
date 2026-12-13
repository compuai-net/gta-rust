//! CPU-level parity gates for the native SWI memory/system bridge
//! (gba-core swi.rs `svc_cpu_set` / `svc_cpu_fast_set` /
//! `svc_get_bios_checksum`), independent of any ROM.
//!
//! Vectors are ported from the emibios Zig test-suite
//! (`emibios-src/tests/memory/swi_cpu_set_test.zig`,
//!  `swi_cpu_fast_set_test.zig`, `tests/system/swi_get_bios_checksum_test.zig`)
//! -- the ground truth the SWITESTS ROM checks against -- with the destination
//! given an explicit sentinel so "no overrun" / "nowrite" are asserted against
//! a value the service must never produce (stronger than the Zig zero-fill).
//!
//! CpuSet  (0x0B): r2 = count | fill(bit24) | word(bit26); 16/32-bit copy/fill;
//!                 r3 = 0x170 residue; BIOS-region src + count0 + end-guard skip.
//! CpuFastSet(0x0C): 32-bit copy/fill in 8-word blocks, count rounds up;
//!                 copy advances r0/r1, fill advances r1; guard -> r3 = 0x170.
use gba_core::bus::MemBus;
use gba_core::cpu::Cpu;
use gba_tests::testbus::TestBus;

const EWRAM: u32 = 0x0200_0000;
const SENT: u32 = 0xABCD_EF01; // sentinel the services must never write on a skip

fn w32(b: &mut TestBus, a: u32, v: u32) {
    b.write32(a, v, 0);
}
fn r32(b: &mut TestBus, a: u32) -> u32 {
    b.read32(a, 0, false)
}
fn w16(b: &mut TestBus, a: u32, v: u16) {
    b.write16(a, v, 0);
}
fn r16(b: &mut TestBus, a: u32) -> u16 {
    b.read16(a, 0, false)
}

/// Fill `n` u32s at `addr` with the Zig copy-pattern i*0x01010101 + 0xF00D.
fn pattern(b: &mut TestBus, addr: u32, n: u32) {
    for i in 0..n {
        w32(
            b,
            addr + i * 4,
            i.wrapping_mul(0x0101_0101).wrapping_add(0xF00D),
        );
    }
}
fn pattern_at(i: u32) -> u32 {
    i.wrapping_mul(0x0101_0101).wrapping_add(0xF00D)
}

/// Paint `n` u32s at `addr` with the sentinel.
fn sentinel(b: &mut TestBus, addr: u32, n: u32) {
    for i in 0..n {
        w32(b, addr + i * 4, SENT);
    }
}

// --------------------------- GetBiosChecksum ---------------------------
#[test]
fn get_bios_checksum_fingerprint() {
    let mut cpu = Cpu::default();
    cpu.r[2] = 0xABCD_EF12; // must be preserved
    cpu.svc_get_bios_checksum();
    assert_eq!(cpu.r[0], 0xBAAE_187F, "r0 retail checksum");
    assert_eq!(cpu.r[1], 1, "r1");
    assert_eq!(cpu.r[2], 0xABCD_EF12, "r2 preserved");
    assert_eq!(cpu.r[3], 0x4000, "r3 = end of BIOS");
}

// ------------------------------ CpuFastSet -----------------------------
#[test]
fn cpu_fast_set_copy_64() {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let (src, dst) = (EWRAM, EWRAM + 0x1000);
    pattern(b, src, 64);
    sentinel(b, dst, 64);
    let mut cpu = Cpu::default();
    cpu.r[0] = src;
    cpu.r[1] = dst;
    cpu.r[2] = 64;
    cpu.svc_cpu_fast_set(b);
    for i in 0..64u32 {
        assert_eq!(r32(b, dst + i * 4), pattern_at(i), "copy word {i}");
    }
    assert_eq!(cpu.r[0], src + 256, "copy advances r0");
    assert_eq!(cpu.r[1], dst + 256, "copy advances r1");
}

#[test]
fn cpu_fast_set_min_block_8() {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let (src, dst) = (EWRAM, EWRAM + 0x1000);
    pattern(b, src, 8);
    let mut cpu = Cpu::default();
    cpu.r[0] = src;
    cpu.r[1] = dst;
    cpu.r[2] = 8;
    cpu.svc_cpu_fast_set(b);
    for i in 0..8u32 {
        assert_eq!(r32(b, dst + i * 4), pattern_at(i));
    }
}

#[test]
fn cpu_fast_set_rounds_up_to_block() {
    // count=5 -> one full 8-word block, no overrun past it; count=12 -> 16.
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let src = EWRAM;
    let d5 = EWRAM + 0x1000;
    let d12 = EWRAM + 0x2000;
    for i in 0..16u32 {
        w32(b, src + i * 4, 0xA000_0000 | i);
    }
    sentinel(b, d5, 16);
    sentinel(b, d12, 16);
    let mut c5 = Cpu::default();
    c5.r[0] = src;
    c5.r[1] = d5;
    c5.r[2] = 5;
    c5.svc_cpu_fast_set(b);
    for i in 0..8u32 {
        assert_eq!(r32(b, d5 + i * 4), 0xA000_0000 | i, "round5 word {i}");
    }
    for i in 8..16u32 {
        assert_eq!(r32(b, d5 + i * 4), SENT, "round5 no overrun {i}");
    }
    let mut c12 = Cpu::default();
    c12.r[0] = src;
    c12.r[1] = d12;
    c12.r[2] = 12;
    c12.svc_cpu_fast_set(b);
    for i in 0..16u32 {
        assert_eq!(r32(b, d12 + i * 4), 0xA000_0000 | i, "round12 word {i}");
    }
}

#[test]
fn cpu_fast_set_fill() {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let src = EWRAM;
    let dst = EWRAM + 0x1000;
    w32(b, src, 0x1234_5678); // fixed fill source word
    sentinel(b, dst, 24);
    let mut cpu = Cpu::default();
    cpu.r[0] = src;
    cpu.r[1] = dst;
    cpu.r[2] = 24 | (1 << 24);
    cpu.svc_cpu_fast_set(b);
    for i in 0..24u32 {
        assert_eq!(r32(b, dst + i * 4), 0x1234_5678, "fill word {i}");
    }
    assert_eq!(cpu.r[3], 0x1234_5678, "fill r3 = fill value");
    assert_eq!(cpu.r[1], dst + 96, "fill advances r1");
}

#[test]
fn cpu_fast_set_guard_bios_src() {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let dst = EWRAM + 0x1000;
    sentinel(b, dst, 16);
    let mut cpu = Cpu::default();
    cpu.r[0] = 0x0100_0000; // BIOS region: no bits in 0x0E000000 -> skip
    cpu.r[1] = dst;
    cpu.r[2] = 16;
    cpu.svc_cpu_fast_set(b);
    for i in 0..16u32 {
        assert_eq!(r32(b, dst + i * 4), SENT, "guard nowrite {i}");
    }
    assert_eq!(cpu.r[3], 0x170, "guard r3 residue");
}

#[test]
fn cpu_fast_set_count0_nowrite() {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let src = EWRAM;
    let dst = EWRAM + 0x1000;
    pattern(b, src, 16);
    sentinel(b, dst, 8);
    let mut cpu = Cpu::default();
    cpu.r[0] = src;
    cpu.r[1] = dst;
    cpu.r[2] = 0;
    cpu.r[3] = 0x5555_5555; // untouched on count 0
    cpu.svc_cpu_fast_set(b);
    for i in 0..8u32 {
        assert_eq!(r32(b, dst + i * 4), SENT, "count0 nowrite {i}");
    }
    assert_eq!(cpu.r[3], 0x5555_5555, "count0 leaves r3");
}

#[test]
fn cpu_fast_set_count_masked_21bit() {
    // r2 = 8 | (1<<21): the 0x200000 bit is masked off -> count 8.
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let src = EWRAM;
    let dst = EWRAM + 0x1000;
    for i in 0..16u32 {
        w32(b, src + i * 4, 0xB000_0000 | i);
    }
    sentinel(b, dst, 16);
    let mut cpu = Cpu::default();
    cpu.r[0] = src;
    cpu.r[1] = dst;
    cpu.r[2] = 8 | (1 << 21);
    cpu.svc_cpu_fast_set(b);
    for i in 0..8u32 {
        assert_eq!(r32(b, dst + i * 4), 0xB000_0000 | i);
    }
    for i in 8..16u32 {
        assert_eq!(r32(b, dst + i * 4), SENT, "mask tail {i}");
    }
}

// -------------------------------- CpuSet ------------------------------
#[test]
fn cpu_set_copy32() {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let src32 = [
        0x1111_1111u32,
        0x2222_2222,
        0xDEAD_BEEF,
        0,
        0x0FF0_0FF0,
        0xFFFF_FFFF,
        7,
        0x8000_0000,
    ];
    let (src, dst) = (EWRAM, EWRAM + 0x1000);
    for (i, &v) in src32.iter().enumerate() {
        w32(b, src + i as u32 * 4, v);
    }
    let mut cpu = Cpu::default();
    cpu.r[0] = src;
    cpu.r[1] = dst;
    cpu.r[2] = src32.len() as u32 | (1 << 26);
    cpu.svc_cpu_set(b);
    for (i, &v) in src32.iter().enumerate() {
        assert_eq!(r32(b, dst + i as u32 * 4), v, "copy32 word {i}");
    }
    assert_eq!(cpu.r[3], 0x170, "r3 residue");
    assert_eq!(cpu.r[0], src + 32, "32-bit copy advances r0");
    assert_eq!(cpu.r[1], dst + 32, "32-bit copy advances r1");
}

#[test]
fn cpu_set_copy16() {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let src16 = [
        0x1234u16, 0xABCD, 0, 0xFFFF, 0x8000, 0x0001, 0x7FFF, 0x4242, 0xF00D,
    ];
    let (src, dst) = (EWRAM, EWRAM + 0x1000);
    for (i, &v) in src16.iter().enumerate() {
        w16(b, src + i as u32 * 2, v);
    }
    let mut cpu = Cpu::default();
    cpu.r[0] = src;
    cpu.r[1] = dst;
    cpu.r[2] = src16.len() as u32; // 16-bit, no fill
    cpu.svc_cpu_set(b);
    for (i, &v) in src16.iter().enumerate() {
        assert_eq!(r16(b, dst + i as u32 * 2), v, "copy16 hw {i}");
    }
    assert_eq!(cpu.r[3], 0x170);
    assert_eq!(cpu.r[0], src, "16-bit leaves r0");
    assert_eq!(cpu.r[1], dst, "16-bit leaves r1");
}

#[test]
fn cpu_set_fill32() {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let src = EWRAM;
    let dst = EWRAM + 0x1000;
    w32(b, src, 0xCAFE_BABE);
    sentinel(b, dst, 12);
    let mut cpu = Cpu::default();
    cpu.r[0] = src;
    cpu.r[1] = dst;
    cpu.r[2] = 12 | (1 << 24) | (1 << 26);
    cpu.svc_cpu_set(b);
    for i in 0..12u32 {
        assert_eq!(r32(b, dst + i * 4), 0xCAFE_BABE, "fill32 {i}");
    }
    assert_eq!(cpu.r[3], 0x170);
}

#[test]
fn cpu_set_fill16() {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let src = EWRAM;
    let dst = EWRAM + 0x1000;
    w16(b, src, 0xBEEF);
    for i in 0..20u32 {
        w16(b, dst + i * 2, 0xABCD);
    }
    let mut cpu = Cpu::default();
    cpu.r[0] = src;
    cpu.r[1] = dst;
    cpu.r[2] = 20 | (1 << 24);
    cpu.svc_cpu_set(b);
    for i in 0..20u32 {
        assert_eq!(r16(b, dst + i * 2), 0xBEEF, "fill16 {i}");
    }
    assert_eq!(cpu.r[3], 0x170);
}

#[test]
fn cpu_set_count0_nowrite() {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let src = EWRAM;
    let dst = EWRAM + 0x1000;
    pattern(b, src, 4);
    sentinel(b, dst, 4);
    let mut cpu = Cpu::default();
    cpu.r[0] = src;
    cpu.r[1] = dst;
    cpu.r[2] = 1 << 26;
    cpu.svc_cpu_set(b);
    for i in 0..4u32 {
        assert_eq!(r32(b, dst + i * 4), SENT, "count0 nowrite {i}");
    }
    assert_eq!(cpu.r[3], 0x170);
}

#[test]
fn cpu_set_guard_bios_src() {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let dst = EWRAM + 0x1000;
    sentinel(b, dst, 16);
    let mut cpu = Cpu::default();
    cpu.r[0] = 0x0100_0000; // BIOS region -> skip
    cpu.r[1] = dst;
    cpu.r[2] = 16 | (1 << 26);
    cpu.svc_cpu_set(b);
    for i in 0..16u32 {
        assert_eq!(r32(b, dst + i * 4), SENT, "guard nowrite {i}");
    }
    assert_eq!(cpu.r[3], 0x170);
}
