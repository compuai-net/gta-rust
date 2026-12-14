//! Raw VRAM + PPU-Register-Dump nach N Frames mit BIOS.
//! usage: vramdump <rom> <bios> <out.bin> <frames>
//! Layout: 16-BYTE-Header (DISPCNT u16, 5x BG-CNT u16, PC u32, dann 0x18000 VRAM)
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
    let mut buf: Vec<u8> = Vec::with_capacity(16 + 0x18000);
    buf.extend_from_slice(&m.bus.read16(0x0400_0000, 0, false).to_le_bytes());
    for i in 0..5u32 {
        buf.extend_from_slice(&m.bus.read16(0x0400_0008 + i * 2, 0, false).to_le_bytes());
    }
    buf.extend_from_slice(&m.cpu.r[15].to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    for addr in (0x0600_0000u32..0x0601_8000) {
        buf.push(m.bus.read8(addr, 0, false));
    }
    std::fs::File::create(out).unwrap().write_all(&buf).unwrap();
    println!("done -> {} ({} bytes)", out, buf.len());
}
