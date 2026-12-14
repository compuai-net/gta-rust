//! PPU-Voll-Dump: 40B-Header + 1KB Palette + 96KB VRAM.
//! usage: ppudump <rom> <bios> <out.bin> <frames>
//! Header: DISPCNT,DISPSTAT,VCOUNT,IE,IF (u16), BGCNT0-4 (5xu16),
//!         WIN0H,WIN0V,WIN1H,WIN1V (4xu16), PC(u32), IME(u32), pad(u32)
use gba_core::machine::{Machine, SavOpts};
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let rom = &a[1];
    let bios = &a[2];
    let out = &a[3];
    let frames: u64 = a[4].parse().unwrap();
    let mut m = Machine::new();
    assert!(m.load_bios(bios));
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot(rom, &sav));
    m.run_to_cycle(frames * 280_896, 0);
    let mut r16 = |addr: u32| m.bus.read16(addr, 0, false);
    let mut buf: Vec<u8> = Vec::with_capacity(40 + 1024 + 0x18000);
    buf.extend_from_slice(&r16(0x0400_0000).to_le_bytes());
    buf.extend_from_slice(&r16(0x0400_0004).to_le_bytes());
    buf.extend_from_slice(&r16(0x0400_0006).to_le_bytes());
    buf.extend_from_slice(&r16(0x0400_0200).to_le_bytes());
    buf.extend_from_slice(&r16(0x0400_0202).to_le_bytes());
    for i in 0..5u32 {
        buf.extend_from_slice(&r16(0x0400_0008 + i * 2).to_le_bytes());
    }
    for i in 0..4u32 {
        buf.extend_from_slice(&r16(0x0400_0010 + i * 2).to_le_bytes());
    }
    buf.extend_from_slice(&m.cpu.r[15].to_le_bytes());
    buf.extend_from_slice(&(((m.cpu.cpsr >> 7) & 1) as u32).to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    for addr in (0x0500_0000u32..0x0500_0400) {
        buf.push(m.bus.read8(addr, 0, false));
    }
    for addr in (0x0600_0000u32..0x0601_8000) {
        buf.push(m.bus.read8(addr, 0, false));
    }
    std::fs::File::create(out).unwrap().write_all(&buf).unwrap();
    println!("done -> {} ({} bytes)", out, buf.len());
}
