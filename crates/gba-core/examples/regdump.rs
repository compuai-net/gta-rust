//! regdump: PPU-Vollzustand fuer den Vergleich — Display-IO-Block + Palette + volles VRAM.
//! usage: regdump <rom> <bios> <out.bin> <frames>
//! Layout (99424 B):
//!   0x0000..0x0060  Display-IO 0x04000000..0x04000060 als 48xu16 LE
//!                   (DISPCNT,DISPSTAT,VCOUNT,BG0-3CNT,BG0-3HOFS/VOFS,
//!                    BG2PA..D,BG2X/Y,BG3PA..D,BG3X/Y,WIN0/1H/V,WININ,WINOUT,MOSAIC,BLDCNT,BLDALPHA,BLDY)
//!   0x0060..0x0460  Palette 0x05000000..0x05000400 (1024 B, byte-wise)
//!   0x0460..0x18460 VRAM 0x06000000..0x06018000 (96K, byte-wise)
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
    let mut buf: Vec<u8> = Vec::with_capacity(0x60 + 0x400 + 0x18000);
    for i in 0..48u32 {
        buf.extend_from_slice(&m.bus.read16(0x0400_0000 + i * 2, 0, false).to_le_bytes());
    }
    for addr in (0x0500_0000u32..0x0500_0400) { buf.push(m.bus.read8(addr, 0, false)); }
    for addr in (0x0600_0000u32..0x0601_8000) { buf.push(m.bus.read8(addr, 0, false)); }
    std::fs::File::create(out).unwrap().write_all(&buf).unwrap();
    println!("done -> {} ({} bytes)", out, buf.len());
}
