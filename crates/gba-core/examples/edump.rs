//! EDump: VRAM(64K) + EWRAM-Scratch-Regionen nach N Frames mit BIOS.
//! usage: edump <rom> <bios> <out.bin> <frames>
//! Layout: Header 16B (DISPCNT u16, BGCNT0-3 u16x4, PC u32, IME u32)
//!         + VRAM 0x06000000..0x06010000 (64K)
//!         + EWRAM 0x0200C000..0x0200E000 (8K)
//!         + EWRAM 0x03007800..0x03008400 (3K)
use gba_core::machine::{Machine, SavOpts};
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let rom = &a[1]; let bios = &a[2]; let out = &a[3];
    let frames: u64 = a[4].parse().unwrap();
    let mut m = Machine::new();
    assert!(m.load_bios(bios));
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot(rom, &sav));
    m.run_to_cycle(frames * 280_896, 0);
    let mut buf: Vec<u8> = Vec::with_capacity(16 + 0x10000 + 0x2000 + 0xC00);
    buf.extend_from_slice(&m.bus.read16(0x0400_0000, 0, false).to_le_bytes());
    for i in 0..4u32 { buf.extend_from_slice(&m.bus.read16(0x0400_0008 + i * 2, 0, false).to_le_bytes()); }
    buf.extend_from_slice(&m.cpu.r[15].to_le_bytes());
    buf.extend_from_slice(&(((m.cpu.cpsr >> 7) & 1) as u32).to_le_bytes());
    for addr in (0x0600_0000u32..0x0601_0000) { buf.push(m.bus.read8(addr, 0, false)); }
    for addr in (0x0200_C000u32..0x0200_E000) { buf.push(m.bus.read8(addr, 0, false)); }
    for addr in (0x0300_7800u32..0x0300_8400) { buf.push(m.bus.read8(addr, 0, false)); }
    std::fs::File::create(out).unwrap().write_all(&buf).unwrap();
    println!("done -> {} ({} bytes)", out, buf.len());
}
