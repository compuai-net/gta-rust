//! palpatch -- Beweis-Test: Palette von mGBA uebernehmen und neu rendern.
//! usage: palpatch <rom> <bios> <out.rgb> <frames> <pal.bin>
//! pal.bin = 1024 Bytes im adump/ppu_full-Layout (byte-wise ab 0x05000000).
use gba_core::machine::{Machine, SavOpts};
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 6 { eprintln!("usage: palpatch <rom> <bios> <out.rgb> <frames> <pal.bin>"); std::process::exit(2); }
    let mut m = Machine::new();
    assert!(m.load_bios(&a[2]), "bios load failed");
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot(&a[1], &sav), "boot failed");
    let frames: u64 = a[4].parse().unwrap();
    for _ in 0..frames { m.run_frame(); }
    let pal = std::fs::read(&a[5]).unwrap();
    assert_eq!(pal.len(), 1024, "pal.bin must be 1024 bytes");
    let words = m.bus.palette_mut();
    for i in 0..512 {
        words[i] = u16::from_le_bytes([pal[i * 2], pal[i * 2 + 1]]);
    }
    let mut rgb = Vec::with_capacity(240 * 160 * 3);
    for &w in m.fb() {
        let r = (w & 0x1f) as u8; let g = ((w >> 5) & 0x1f) as u8; let b = ((w >> 10) & 0x1f) as u8;
        rgb.push(r << 3); rgb.push(g << 3); rgb.push(b << 3);
    }
    std::fs::File::create(&a[3]).unwrap().write_all(&rgb).unwrap();
    println!("done -> {} (frames={} palette patched from {})", a[3], frames, a[5]);
}
