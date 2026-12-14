//! adump: ALIGNED PPU-Dump — run_frame() x N (identisch zu bootprobe/FB-Tools),
//! voller Zustand (Display-IO 48xu16 + Palette 1KB + VRAM 96KB, byte-wise,
//! Layout identisch zu regdump.rs / mgba ppu_full.c) + Framebuffer (RGB888)
//! zur Verifikation, dass dieser Zustand dem gerenderten (Glitch-)Frame ist.
//! usage: adump <rom> <bios> <out.bin> <out.rgb> <frames>
use gba_core::machine::{Machine, SavOpts};
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 6 { eprintln!("usage: adump <rom> <bios> <out.bin> <out.rgb> <frames>"); std::process::exit(2); }
    let rom = &a[1]; let bios = &a[2]; let out = &a[3]; let out_rgb = &a[4];
    let frames: u64 = a[5].parse().unwrap();
    let mut m = Machine::new();
    assert!(m.load_bios(bios), "bios load failed");
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot(rom, &sav), "boot failed");
    for _ in 0..frames { m.run_frame(); }
    let mut buf = Vec::with_capacity(0x60 + 0x400 + 0x18000);
    for i in 0..48u32 { buf.extend_from_slice(&m.bus.read16(0x0400_0000 + i * 2, 0, false).to_le_bytes()); }
    for addr in (0x0500_0000u32..0x0500_0400) { buf.push(m.bus.read8(addr, 0, false)); }
    for addr in (0x0600_0000u32..0x0601_8000) { buf.push(m.bus.read8(addr, 0, false)); }
    std::fs::File::create(out).unwrap().write_all(&buf).unwrap();
    let mut rgb = Vec::with_capacity(240 * 160 * 3);
    for &w in m.fb() {
        let r = (w & 0x1f) as u8; let g = ((w >> 5) & 0x1f) as u8; let b = ((w >> 10) & 0x1f) as u8;
        rgb.push(r << 3); rgb.push(g << 3); rgb.push(b << 3);
    }
    std::fs::File::create(out_rgb).unwrap().write_all(&rgb).unwrap();
    println!("done -> {} (+{}) DISPCNT={:04x} BG0CNT={:04x} BG1CNT={:04x} BG2CNT={:04x} BG3CNT={:04x} PC={:08x}",
        out, out_rgb,
        m.bus.read16(0x0400_0000, 0, false), m.bus.read16(0x0400_0008, 0, false),
        m.bus.read16(0x0400_000A, 0, false), m.bus.read16(0x0400_000C, 0, false),
        m.bus.read16(0x0400_000E, 0, false), m.cpu.r[15]);
}
