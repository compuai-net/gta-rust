//! CPU-level parity gates for the native LZ77 unpack bridge
//! (gba-core swi.rs `svc_lz77_uncomp_wram` / `svc_lz77_uncomp_vram`).
//!
//! Vectors ported from the emibios Zig suite
//! (`emibios-src/tests/decompression/swi_lz77_test.zig` + `codec.zig` lz77):
//! the fixture compresses with the same type-1 LZ77 encoder the SWI decodes
//! (min_disp 1 for WRAM, 2 for VRAM's 16-bit path), and the destination carries
//! a sentinel so the written extent and the untouched guard region are both
//! asserted. Includes the size0 + final-match-overshoot + guard cases from the
//! Zig `malformed` / `guard` tests. Cycle counts are not reproduced (native
//! services run at emulator speed), so only memory + r0/r1/r3 are checked.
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

/// Port of codec.zig `lz77`: type-1 LZ77 compressor. `min_disp` is 1 for WRAM
/// and 2 for VRAM's 16-bit write path. Header (0x10, len), padded to 4.
fn lz77_compress(data: &[u8], min_disp: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let h = (data.len() as u32) << 8 | 0x10;
    out.extend_from_slice(&h.to_le_bytes());
    let mut i = 0usize;
    while i < data.len() {
        let flag_at = out.len();
        out.push(0); // flag placeholder, back-filled below
        let mut flags = 0u8;
        for k in 0..8usize {
            if i >= data.len() {
                break;
            }
            let mut best_len = 0usize;
            let mut best_disp = 0usize;
            let jstart = i.saturating_sub(0x1000);
            let mut j = jstart;
            while j + min_disp <= i {
                let mut l = 0usize;
                while l < 18 && i + l < data.len() && data[j + l] == data[i + l] {
                    l += 1;
                }
                if l >= 3 && l > best_len {
                    best_len = l;
                    best_disp = i - j;
                }
                j += 1;
            }
            if best_len >= 3 {
                flags |= 0x80 >> k;
                let d = best_disp - 1;
                out.push((((best_len - 3) << 4) | (d >> 8)) as u8);
                out.push((d & 0xff) as u8);
                i += best_len;
            } else {
                out.push(data[i]);
                i += 1;
            }
        }
        out[flag_at] = flags;
    }
    while out.len() % 4 != 0 {
        out.push(0);
    }
    out
}

/// zig `mixed(n)`: element i = (i * 7 + (i / 13) * 3) & 0xff.
fn mixed(n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| ((i * 7 + (i / 13) * 3) & 0xFF) as u8)
        .collect()
}

fn round_wram(data: &[u8]) {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let comp = lz77_compress(data, 1);
    put_bytes(b, SRC, &comp);
    paint(b, DST, data.len() + GUARD);
    let mut cpu = Cpu::default();
    cpu.r[0] = SRC;
    cpu.r[1] = DST;
    cpu.r[2] = 0xDEAD_BEEF;
    cpu.svc_lz77_uncomp_wram(b);
    let got = get_bytes(b, DST, data.len() + GUARD);
    assert_eq!(&got[..data.len()], data, "0x11 roundtrip");
    assert!(
        got[data.len()..].iter().all(|&x| x == SENT),
        "0x11 guard region"
    );
    assert_eq!(cpu.r[2], 0xDEAD_BEEF, "0x11 r2 preserved");
    assert_eq!(cpu.r[3], 0x170, "0x11 r3");
    assert_eq!(cpu.r[1], DST + data.len() as u32, "0x11 r1 = bytes written");
}

fn round_vram(data: &[u8]) {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let comp = lz77_compress(data, 2);
    put_bytes(b, SRC, &comp);
    paint(b, DST, data.len() + GUARD);
    let mut cpu = Cpu::default();
    cpu.r[0] = SRC;
    cpu.r[1] = DST;
    cpu.svc_lz77_uncomp_vram(b);
    let got = get_bytes(b, DST, data.len() + GUARD);
    assert_eq!(&got[..data.len()], data, "0x12 roundtrip");
    assert!(
        got[data.len()..].iter().all(|&x| x == SENT),
        "0x12 guard region"
    );
    assert_eq!(cpu.r[3], 0x170, "0x12 r3");
    assert_eq!(cpu.r[1], DST + data.len() as u32, "0x12 r1");
}

#[test]
fn lz77_wram_vectors() {
    round_wram(b"A");
    round_wram(b"Hi");
    round_wram(b"abc");
    round_wram(b"Hello, GBA BIOS -- decompress me!");
    round_wram(b"ABABABABABABABABABAB");
    round_wram(&[0x5A; 100]);
    round_wram(&mixed(777));
}

#[test]
fn lz77_vram_vectors() {
    round_vram(b"Hi");
    round_vram(b"GBA!");
    round_vram(b"ABABABABABABABABABAB");
    round_vram(&[0x5A; 100]);
    round_vram(&mixed(778));
}

#[test]
fn lz77_size0_nowrite() {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    put_bytes(b, SRC, &[0x10, 0, 0, 0]);
    paint(b, DST, 8);
    let mut cpu = Cpu::default();
    cpu.r[0] = SRC;
    cpu.r[1] = DST;
    cpu.svc_lz77_uncomp_wram(b);
    assert!(
        get_bytes(b, DST, 8).iter().all(|&x| x == SENT),
        "size0 nowrite"
    );
    assert_eq!(cpu.r[0], SRC + 4, "size0 r0");
    assert_eq!(cpu.r[3], 0x170, "size0 r3");
}

#[test]
fn lz77_final_match_overshoot() {
    // size=6, but a disp=0 RLE back-reference of len 18 runs in full:
    // literal 'A' then 18 more 'A' -> 19 bytes written, overshooting size.
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let trunc = [0x10u8, 6, 0, 0, 0x40, 0x41, 0xF0, 0x00];
    put_bytes(b, SRC, &trunc);
    paint(b, DST, 32);
    let mut cpu = Cpu::default();
    cpu.r[0] = SRC;
    cpu.r[1] = DST;
    cpu.svc_lz77_uncomp_wram(b);
    let got = get_bytes(b, DST, 32);
    assert!(
        got[..19].iter().all(|&x| x == 0x41),
        "final match overshoot (19 x 'A')"
    );
    assert_eq!(cpu.r[1], DST + 19, "overshoot r1 = bytes written");
}

#[test]
fn lz77_guard_bios_src() {
    for kind in 0..2 {
        let mut bus = Box::new(TestBus::new());
        let b = bus.as_mut();
        let data = mixed(64);
        paint(b, DST, data.len() + GUARD);
        let mut cpu = Cpu::default();
        cpu.r[0] = 0x0100_0000;
        cpu.r[1] = DST;
        if kind == 0 {
            cpu.svc_lz77_uncomp_wram(b);
        } else {
            cpu.svc_lz77_uncomp_vram(b);
        }
        let got = get_bytes(b, DST, data.len() + GUARD);
        assert!(got.iter().all(|&x| x == SENT), "guard nowrite kind {kind}");
        assert_eq!(cpu.r[3], 0x170, "guard r3 kind {kind}");
    }
}

#[test]
fn lz77_svc_call_dispatch() {
    // svc_call must route 0x11 -> WRAM and 0x12 -> VRAM.
    let data = b"ABABABABABABABABABAB";
    for (num, vram) in [(0x11u8, false), (0x12, true)] {
        let mut bus = Box::new(TestBus::new());
        let b = bus.as_mut();
        let comp = lz77_compress(data, if vram { 2 } else { 1 });
        put_bytes(b, SRC, &comp);
        paint(b, DST, data.len() + GUARD);
        let mut cpu = Cpu::default();
        cpu.r[0] = SRC;
        cpu.r[1] = DST;
        cpu.svc_call(num, b);
        let got = get_bytes(b, DST, data.len());
        assert_eq!(&got, data, "svc_call {num:#04x} dispatch");
    }
}
