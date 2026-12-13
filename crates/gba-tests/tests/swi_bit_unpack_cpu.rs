//! CPU-level parity gate for the native BitUnpack bridge
//! (gba-core swi.rs `svc_bit_unpack`).
//!
//! Vectors ported from the emibios Zig suite
//! (`emibios-src/tests/decompression/swi_bit_unpack_test.zig` + `codec.zig`
//! bitunpack): the reference model `bitunpack_ref` below is a direct port of
//! codec.bitunpack, and the width matrix / offsets / zero-flag cases are the
//! Zig `widths` matrix verbatim. The destination carries a sentinel so the
//! written extent (whole 32-bit words only) and the untouched guard region are
//! both asserted. Includes the Zig `guard` (BIOS-region source) and `degenerate`
//! (src_len 0) cases. Cycle counts are not reproduced.
use gba_core::bus::MemBus;
use gba_core::cpu::Cpu;
use gba_tests::testbus::TestBus;

const EWRAM: u32 = 0x0200_0000;
const SRC: u32 = EWRAM;
const INFO: u32 = EWRAM + 0x4000;
const DST: u32 = EWRAM + 0x8000;
const SENT: u8 = 0xAB;
const GUARD: usize = 16;

fn put_bytes(b: &mut TestBus, addr: u32, data: &[u8]) {
    for (i, &v) in data.iter().enumerate() {
        b.write8(addr + i as u32, v, 0);
    }
}
fn get_bytes(b: &mut TestBus, addr: u32, n: usize) -> Vec<u8> {
    (0..n).map(|i| b.read8(addr + i as u32, 0, false)).collect()
}
fn paint(b: &mut TestBus, addr: u32, n: usize) {
    for i in 0..n {
        b.write8(addr + i as u32, SENT, 0);
    }
}

/// Port of codec.zig `bitUnpackInfo`: { u16 src_len; u8 src_width; u8 dest_width; u32 data_offset }.
fn bitunpack_info(src_len: u16, sw: u8, dw: u8, data_offset: u32) -> [u8; 8] {
    let mut p = [0u8; 8];
    p[0..2].copy_from_slice(&src_len.to_le_bytes());
    p[2] = sw;
    p[3] = dw;
    p[4..8].copy_from_slice(&data_offset.to_le_bytes());
    p
}

/// Port of codec.zig `bitunpack` (the ground-truth reference model).
fn bitunpack_ref(src: &[u8], sw: u8, dw: u8, data_offset: u32) -> Vec<u8> {
    let offset = data_offset & 0x7FFF_FFFF;
    let zero = (data_offset >> 31) & 1;
    let sw32 = sw as u32;
    let dw32 = dw as u32;
    let smask = (1u32 << sw32) - 1;
    let mut out: Vec<u8> = Vec::new();
    let mut word: u32 = 0;
    let mut bp: u32 = 0;
    let units = 8u32 / sw32;
    for &byte in src {
        for k in 0..units {
            let v = ((byte as u32) >> (k * sw32)) & smask;
            let o: u32 = if v != 0 || zero != 0 { v + offset } else { 0 };
            word |= o << bp;
            bp += dw32;
            if bp == 32 {
                out.extend_from_slice(&word.to_le_bytes());
                word = 0;
                bp = 0;
            }
        }
    }
    out
}

fn check_case(src: &[u8], sw: u8, dw: u8, offset: u32) {
    let expected = bitunpack_ref(src, sw, dw, offset);
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let info = bitunpack_info(src.len() as u16, sw, dw, offset);
    put_bytes(b, SRC, src);
    put_bytes(b, INFO, &info);
    let span = expected.len() + GUARD;
    paint(b, DST, span);
    let mut cpu = Cpu::default();
    cpu.r[0] = SRC;
    cpu.r[1] = DST;
    cpu.r[2] = INFO;
    cpu.svc_bit_unpack(b);
    let stored = cpu.r[1].wrapping_sub(DST) as usize;
    assert_eq!(
        stored,
        expected.len(),
        "stored len sw={sw} dw={dw} off={offset:#X}"
    );
    let got = get_bytes(b, DST, span);
    assert_eq!(
        &got[..expected.len()],
        &expected[..],
        "bitunpack sw={sw} dw={dw} off={offset:#X}"
    );
    assert!(
        got[expected.len()..].iter().all(|&x| x == SENT),
        "guard region sw={sw} dw={dw}"
    );
    assert_eq!(
        cpu.r[0],
        SRC + src.len() as u32,
        "r0 = src + src_len sw={sw} dw={dw}"
    );
}

#[test]
fn bitunpack_width_matrix() {
    // Verbatim port of the Zig `widths` matrix.
    check_case(&[0b1011_0001, 0b0000_1111], 1, 2, 0);
    check_case(&[0b1011_0001], 1, 4, 0);
    check_case(&[0b1011_0001, 0xF0], 1, 8, 0);
    check_case(&[0b1011_0001], 1, 16, 0);
    check_case(&[0b1011_0001], 1, 32, 0);
    check_case(&[0xE4, 0x1B], 2, 4, 0);
    check_case(&[0xE4], 2, 8, 0);
    check_case(&[0xE4], 2, 16, 0);
    check_case(&[0x21, 0x43], 4, 8, 0);
    check_case(&[0x21], 4, 16, 0);
    check_case(&[0x21], 4, 32, 0);
    check_case(&[0x11, 0x22, 0x33, 0x44], 8, 8, 0);
    check_case(&[0x11, 0x22], 8, 16, 0);
    check_case(&[0x42], 8, 32, 0);
    check_case(&[0b1011_0001, 0xF0], 1, 8, 0x20);
    check_case(&[0b1011_0001, 0xF0], 1, 8, 0x8000_0020);
    check_case(&[0x21, 0x40], 4, 8, 0x10);
    check_case(&[0x21, 0x40], 4, 8, 0x8000_0010);
    check_case(&[0xE4], 2, 8, 0x8000_0005);
    check_case(&[0x00, 0x05], 8, 32, 0x100);
    check_case(&[0x00, 0x05], 8, 32, 0x8000_0100);
}

#[test]
fn bitunpack_larger_fixtures() {
    let b16a: Vec<u8> = (0..16).map(|i| ((i * 53 + 7) & 0xFF) as u8).collect();
    check_case(&b16a, 1, 8, 0x10);
    let b16b: Vec<u8> = (0..16).map(|i| ((i * 29 + 3) & 0xFF) as u8).collect();
    check_case(&b16b, 2, 8, 0x04);
    let b16c: Vec<u8> = (0..16).map(|i| ((i * 37 + 1) & 0xFF) as u8).collect();
    check_case(&b16c, 4, 16, 0x20);
    let b40: Vec<u8> = (0..40).map(|i| ((i * 17 + 9) & 0xFF) as u8).collect();
    check_case(&b40, 8, 8, 0x01);
}

#[test]
fn bitunpack_guard_bios_src() {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let info = bitunpack_info(8, 1, 8, 0);
    put_bytes(b, INFO, &info);
    paint(b, DST, 64);
    let mut cpu = Cpu::default();
    cpu.r[0] = 0x0100_0000;
    cpu.r[1] = DST;
    cpu.r[2] = INFO;
    cpu.svc_bit_unpack(b);
    assert!(
        get_bytes(b, DST, 64).iter().all(|&x| x == SENT),
        "guard nowrite"
    );
    assert_eq!(cpu.r[0], 0x0100_0000, "guard r0 = src");
}

#[test]
fn bitunpack_len0_nowrite() {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let info = bitunpack_info(0, 1, 8, 0);
    put_bytes(b, SRC, &[0xFF; 4]);
    put_bytes(b, INFO, &info);
    paint(b, DST, 8);
    let mut cpu = Cpu::default();
    cpu.r[0] = SRC;
    cpu.r[1] = DST;
    cpu.r[2] = INFO;
    cpu.svc_bit_unpack(b);
    assert!(
        get_bytes(b, DST, 8).iter().all(|&x| x == SENT),
        "len0 nowrite"
    );
    assert_eq!(cpu.r[0], SRC, "len0 r0 = src");
}

#[test]
fn bitunpack_svc_call_dispatch() {
    let src = [0b1011_0001u8, 0xF0];
    let expected = bitunpack_ref(&src, 1, 8, 0x20);
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let info = bitunpack_info(src.len() as u16, 1, 8, 0x20);
    put_bytes(b, SRC, &src);
    put_bytes(b, INFO, &info);
    paint(b, DST, expected.len() + GUARD);
    let mut cpu = Cpu::default();
    cpu.r[0] = SRC;
    cpu.r[1] = DST;
    cpu.r[2] = INFO;
    cpu.svc_call(0x10, b);
    let got = get_bytes(b, DST, expected.len());
    assert_eq!(&got, &expected[..], "svc_call 0x10 dispatch");
}
