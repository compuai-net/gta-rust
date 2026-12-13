//! CPU-level parity gates for the native Diff-unfilter bridge
//! (gba-core swi.rs `svc_diff8_wram` / `svc_diff8_vram` / `svc_diff16`).
//!
//! Vectors ported from the emibios Zig suite
//! (`emibios-src/tests/decompression/swi_diff_test.zig` + `codec.zig`
//! diff8/diff16): the fixture compresses the data with a prefix-difference
//! filter (header word `type | len<<8`, LE, zero-padded to 4 bytes), the SWI
//! must invert it back to the original. Destination carries a sentinel so the
//! written extent and the untouched guard region are both asserted.
use gba_core::bus::MemBus;
use gba_core::cpu::Cpu;
use gba_tests::testbus::TestBus;

const EWRAM: u32 = 0x0200_0000;
const SRC: u32 = EWRAM;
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

/// diff8 fixture: header(0x81) + prefix differences, padded to 4 bytes.
fn diff8_compress(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let h = (data.len() as u32) << 8 | 0x81;
    out.extend_from_slice(&h.to_le_bytes());
    let mut prev: u8 = 0;
    for &b in data {
        out.push(b.wrapping_sub(prev));
        prev = b;
    }
    while out.len() % 4 != 0 {
        out.push(0);
    }
    out
}
/// diff16 fixture: header(0x82) + LE u16 prefix differences, padded to 4.
fn diff16_compress(data: &[u8]) -> Vec<u8> {
    assert!(data.len().is_multiple_of(2));
    let mut out = Vec::new();
    let h = (data.len() as u32) << 8 | 0x82;
    out.extend_from_slice(&h.to_le_bytes());
    let mut prev: u16 = 0;
    let mut i = 0;
    while i < data.len() {
        let v = u16::from_le_bytes([data[i], data[i + 1]]);
        out.extend_from_slice(&v.wrapping_sub(prev).to_le_bytes());
        prev = v;
        i += 2;
    }
    while out.len() % 4 != 0 {
        out.push(0);
    }
    out
}

fn ramp8() -> Vec<u8> {
    (0..256u32).map(|i| (i & 0xFF) as u8).collect()
}
fn noisy() -> Vec<u8> {
    (0..400u32).map(|i| ((i * 97 + 13) & 0xFF) as u8).collect()
}
fn r16() -> Vec<u8> {
    let mut v = Vec::new();
    for i in 0..200u32 {
        v.extend_from_slice(&((i.wrapping_mul(0x0789)) as u16).to_le_bytes());
    }
    v
}

/// Run an 8-bit->8-bit (0x16) unfilter and check roundtrip + guard region.
fn roundtrip8_wram(data: &[u8]) {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let comp = diff8_compress(data);
    put_bytes(b, SRC, &comp);
    paint(b, DST, data.len() + GUARD);
    let mut cpu = Cpu::default();
    cpu.r[0] = SRC;
    cpu.r[1] = DST;
    cpu.svc_diff8_wram(b);
    let got = get_bytes(b, DST, data.len() + GUARD);
    assert_eq!(&got[..data.len()], data, "0x16 roundtrip");
    assert!(
        got[data.len()..].iter().all(|&x| x == SENT),
        "0x16 guard region"
    );
    assert_eq!(cpu.r[0], SRC + 4 + data.len() as u32, "0x16 r0");
    assert_eq!(cpu.r[1], DST + data.len() as u32, "0x16 r1");
    assert_eq!(cpu.r[3], 0x170, "0x16 r3");
}

/// Run an 8-bit->16-bit (0x17) unfilter and check roundtrip + guard region.
fn roundtrip8_vram(data: &[u8]) {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let comp = diff8_compress(data);
    put_bytes(b, SRC, &comp);
    paint(b, DST, data.len() + GUARD);
    let mut cpu = Cpu::default();
    cpu.r[0] = SRC;
    cpu.r[1] = DST;
    cpu.svc_diff8_vram(b);
    let got = get_bytes(b, DST, data.len() + GUARD);
    assert_eq!(&got[..data.len()], data, "0x17 roundtrip");
    assert!(
        got[data.len()..].iter().all(|&x| x == SENT),
        "0x17 guard region"
    );
    assert_eq!(cpu.r[3], 0x170, "0x17 r3");
}

/// Run a 16-bit (0x18) unfilter and check roundtrip + guard region.
fn roundtrip16(data: &[u8]) {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let comp = diff16_compress(data);
    put_bytes(b, SRC, &comp);
    paint(b, DST, data.len() + GUARD);
    let mut cpu = Cpu::default();
    cpu.r[0] = SRC;
    cpu.r[1] = DST;
    cpu.r[2] = 0xDEAD_BEEF; // preserved
    cpu.svc_diff16(b);
    let got = get_bytes(b, DST, data.len() + GUARD);
    assert_eq!(&got[..data.len()], data, "0x18 roundtrip");
    assert!(
        got[data.len()..].iter().all(|&x| x == SENT),
        "0x18 guard region"
    );
    assert_eq!(cpu.r[2], 0xDEAD_BEEF, "0x18 r2 preserved");
}

#[test]
fn diff8_wram_vectors() {
    roundtrip8_wram(&[0x42]); // first byte verbatim
    roundtrip8_wram(&[1, 3, 6, 10, 15, 21, 28]); // triangular sums
    roundtrip8_wram(&ramp8()); // 256-byte ramp
    roundtrip8_wram(&noisy()); // large deltas wrap mod 256
}

#[test]
fn diff8_vram_vectors() {
    roundtrip8_vram(&noisy());
    roundtrip8_vram(&ramp8());
}

#[test]
fn diff16_vectors() {
    roundtrip16(&0x1234u16.to_le_bytes());
    roundtrip16(&r16()); // large strides wrap mod 65536
}

#[test]
fn diff_guard_bios_src() {
    // BIOS-region source -> skip, destination untouched (all three).
    for kind in 0..3 {
        let mut bus = Box::new(TestBus::new());
        let b = bus.as_mut();
        let data = noisy();
        let comp = if kind == 2 {
            diff16_compress(&data)
        } else {
            diff8_compress(&data)
        };
        let _ = comp; // src is the BIOS address, the fixture is irrelevant
        paint(b, DST, data.len() + GUARD);
        let mut cpu = Cpu::default();
        cpu.r[0] = 0x0100_0000;
        cpu.r[1] = DST;
        match kind {
            0 => cpu.svc_diff8_wram(b),
            1 => cpu.svc_diff8_vram(b),
            _ => cpu.svc_diff16(b),
        }
        let got = get_bytes(b, DST, data.len() + GUARD);
        assert!(got.iter().all(|&x| x == SENT), "guard nowrite kind {kind}");
        let expect_r3 = if kind == 2 { 0xBA4 } else { 0x170 };
        assert_eq!(cpu.r[3], expect_r3, "guard r3 kind {kind}");
    }
}

#[test]
fn diff_size0_nowrite() {
    // Malformed header (size 0): nothing written, registers per residue rules.
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let hdr = [0x81u8, 0, 0, 0]; // size = 0
    put_bytes(b, SRC, &hdr);
    paint(b, DST, 8);
    let mut cpu = Cpu::default();
    cpu.r[0] = SRC;
    cpu.r[1] = DST;
    cpu.svc_diff8_wram(b);
    assert!(
        get_bytes(b, DST, 8).iter().all(|&x| x == SENT),
        "0x16 size0 nowrite"
    );
    assert_eq!(cpu.r[0], SRC + 4, "0x16 size0 r0");
    assert_eq!(cpu.r[1], DST, "0x16 size0 r1");

    let mut cpu16 = Cpu::default();
    cpu16.r[0] = SRC;
    cpu16.r[1] = DST;
    let hdr16 = [0x82u8, 0, 0, 0];
    put_bytes(b, SRC, &hdr16);
    cpu16.svc_diff16(b);
    assert!(
        get_bytes(b, DST, 8).iter().all(|&x| x == SENT),
        "0x18 size0 nowrite"
    );
    assert_eq!(cpu16.r[3], 0xBA4, "0x18 size0 r3");
}
