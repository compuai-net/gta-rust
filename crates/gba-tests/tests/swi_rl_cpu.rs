//! CPU-level parity gates for the native Run-Length unpack bridge
//! (gba-core swi.rs `svc_rl_uncomp_wram` / `svc_rl_uncomp_vram`).
//!
//! Vectors ported from the emibios Zig suite
//! (`emibios-src/tests/decompression/swi_rl_test.zig` + `codec.zig` rl): the
//! fixture compresses with the same run/literal encoder the SWI decodes, and
//! the destination carries a sentinel so the written extent and the untouched
//! guard region are both asserted. Includes the overshoot + size0 + guard
//! cases from the Zig `malformed` / `guard` tests.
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

/// Port of codec.zig `rl`: run-length encode with header(0x30, len), padded to 4.
fn rl_compress(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let h = (data.len() as u32) << 8 | 0x30;
    out.extend_from_slice(&h.to_le_bytes());
    let mut i = 0usize;
    while i < data.len() {
        let mut run = 1usize;
        while i + run < data.len() && run < 130 && data[i + run] == data[i] {
            run += 1;
        }
        if run >= 3 {
            out.push(0x80 | ((run - 3) as u8));
            out.push(data[i]);
            i += run;
        } else {
            let mut lit = 1usize;
            while i + lit < data.len() && lit < 128 {
                if i + lit + 2 < data.len()
                    && data[i + lit] == data[i + lit + 1]
                    && data[i + lit + 1] == data[i + lit + 2]
                {
                    break;
                }
                lit += 1;
            }
            out.push((lit - 1) as u8);
            out.extend_from_slice(&data[i..i + lit]);
            i += lit;
        }
    }
    while out.len() % 4 != 0 {
        out.push(0);
    }
    out
}

/// zig `runs(n)`: element i = (i / 5) & 0xff.
fn runs(n: usize) -> Vec<u8> {
    (0..n).map(|i| ((i / 5) & 0xFF) as u8).collect()
}

fn round_wram(data: &[u8]) {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let comp = rl_compress(data);
    put_bytes(b, SRC, &comp);
    paint(b, DST, data.len() + GUARD);
    let mut cpu = Cpu::default();
    cpu.r[0] = SRC;
    cpu.r[1] = DST;
    cpu.r[2] = 0xDEAD_BEEF;
    cpu.svc_rl_uncomp_wram(b);
    let got = get_bytes(b, DST, data.len() + GUARD);
    assert_eq!(&got[..data.len()], data, "0x14 roundtrip");
    assert!(
        got[data.len()..].iter().all(|&x| x == SENT),
        "0x14 guard region"
    );
    assert_eq!(cpu.r[2], 0xDEAD_BEEF, "0x14 r2 preserved");
    assert_eq!(cpu.r[3], 0x170, "0x14 r3");
    assert_eq!(cpu.r[1], DST + data.len() as u32, "0x14 r1 = bytes written");
}

fn round_vram(data: &[u8]) {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let comp = rl_compress(data);
    put_bytes(b, SRC, &comp);
    paint(b, DST, data.len() + GUARD);
    let mut cpu = Cpu::default();
    cpu.r[0] = SRC;
    cpu.r[1] = DST;
    cpu.svc_rl_uncomp_vram(b);
    let got = get_bytes(b, DST, data.len() + GUARD);
    assert_eq!(&got[..data.len()], data, "0x15 roundtrip");
    assert!(
        got[data.len()..].iter().all(|&x| x == SENT),
        "0x15 guard region"
    );
    assert_eq!(cpu.r[3], 0x170, "0x15 r3");
    assert_eq!(cpu.r[1], DST + data.len() as u32, "0x15 r1");
}

#[test]
fn rl_wram_vectors() {
    round_wram(b"A");
    round_wram(b"Hi");
    round_wram(b"AAA");
    round_wram(b"AAAAAAAABBBBBCCDEFGGGGGG");
    round_wram(&[0xFF; 200]);
    round_wram(&runs(533));
}

#[test]
fn rl_vram_vectors() {
    round_vram(b"Hi");
    round_vram(b"AAAAAAAA");
    round_vram(b"AAAAAAAABBBBBBBBCCCCDDDD");
    round_vram(&[0xFF; 200]);
    round_vram(&runs(534));
}

#[test]
fn rl_final_run_overshoot() {
    // size=4, but a single run of 8 x 0x42 -> the block runs in full.
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    let over = [0x30u8, 4, 0, 0, 0x85, 0x42, 0, 0];
    put_bytes(b, SRC, &over);
    paint(b, DST, 8);
    let mut cpu = Cpu::default();
    cpu.r[0] = SRC;
    cpu.r[1] = DST;
    cpu.svc_rl_uncomp_wram(b);
    assert_eq!(&get_bytes(b, DST, 8), b"BBBBBBBB", "final run overshoot");
}

#[test]
fn rl_size0_nowrite() {
    let mut bus = Box::new(TestBus::new());
    let b = bus.as_mut();
    put_bytes(b, SRC, &[0x30, 0, 0, 0]);
    paint(b, DST, 8);
    let mut cpu = Cpu::default();
    cpu.r[0] = SRC;
    cpu.r[1] = DST;
    cpu.svc_rl_uncomp_wram(b);
    assert!(
        get_bytes(b, DST, 8).iter().all(|&x| x == SENT),
        "size0 nowrite"
    );
    assert_eq!(cpu.r[0], SRC + 4, "size0 r0");
    assert_eq!(cpu.r[3], 0x170, "size0 r3");
}

#[test]
fn rl_guard_bios_src() {
    for kind in 0..2 {
        let mut bus = Box::new(TestBus::new());
        let b = bus.as_mut();
        let data = runs(64);
        let comp = rl_compress(&data);
        let _ = comp;
        paint(b, DST, data.len() + GUARD);
        let mut cpu = Cpu::default();
        cpu.r[0] = 0x0100_0000;
        cpu.r[1] = DST;
        if kind == 0 {
            cpu.svc_rl_uncomp_wram(b);
        } else {
            cpu.svc_rl_uncomp_vram(b);
        }
        let got = get_bytes(b, DST, data.len() + GUARD);
        assert!(got.iter().all(|&x| x == SENT), "guard nowrite kind {kind}");
        assert_eq!(cpu.r[3], 0x170, "guard r3 kind {kind}");
    }
}
