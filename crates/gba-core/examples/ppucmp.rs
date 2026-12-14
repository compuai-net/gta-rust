//! ppucmp -- Beweis-Test: mGBA-Zustand (VRAM+Register) auf UNSEREM PPU rendern.
//!
//! Liest ein vramdump-Bin (20B-Header: DISPCNT, BGCNT0-3, WIN0H; dann 0x18000
//! VRAM-Bytes) aus einem mGBA-Lauf, patcht Register+VRAM in unsere Machine,
//! rendert alle 240 Zeilen neu und schreibt RGB565->RGB888 raw.
//!
//! Interpretation:
//!   Patch-Render == mGBA-Bild  -> unser PPU-Renderer ist ok; Daten-/Upload-Pfad verliert was.
//!   Patch-Render == Rauschen    -> unser PPU-Renderer selbst ist defekt.
//! usage: ppucmp <rom> <bios> <out.rgb> <frames> <dump.bin>
use gba_core::machine::{Machine, SavOpts};
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 6 {
        eprintln!("usage: ppucmp <rom> <bios> <out.rgb> <frames> <dump.bin>");
        std::process::exit(2);
    }
    let mut m = Machine::new();
    assert!(m.load_bios(&a[2]), "bios load failed");
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot(&a[1], &sav), "boot failed");
    let frames: u64 = a[4].parse().unwrap();
    for _ in 0..frames { m.run_frame(); }
    let keep_regs = a.iter().any(|x| x == "--keep-regs");
    let force_dc: Option<u16> = a.windows(2).position(|w| w[0] == "--force-dispcnt")
        .and_then(|i| a.get(i + 1).and_then(|s| u16::from_str_radix(s, 16).ok()));
    let keep_vram = a.iter().any(|x| x == "--keep-vram");
    let dump = std::fs::read(&a[5]).unwrap();
    assert!(dump.len() >= 20 + 0x18000, "dump too small: {}", dump.len());
    // Header: DISPCNT u16, BGCNT0-3 u16 x4, WIN0H u16, PC u32, pad u32
    let dispcnt = u16::from_le_bytes([dump[0], dump[1]]);
    let bgcnt: [u16; 4] = [
        u16::from_le_bytes([dump[2], dump[3]]),
        u16::from_le_bytes([dump[4], dump[5]]),
        u16::from_le_bytes([dump[6], dump[7]]),
        u16::from_le_bytes([dump[8], dump[9]]),
    ];
    let win0h = u16::from_le_bytes([dump[10], dump[11]]);
    if !keep_regs {
        m.bus.write16(0x04000000, dispcnt, 0);
        for i in 0..4 {
            m.bus.write16(0x04000008 + i as u32 * 2, bgcnt[i], 0);
        }
        m.bus.write16(0x04000010, win0h, 0);
    }
    // VRAM bytes übernehmen
    if !keep_vram {
        let vb = m.bus.vram_mut();
        vb.copy_from_slice(&dump[20..20 + 0x18000]);
    }
    if let Some(fd) = force_dc {
        m.bus.write16(0x04000000, fd, 0);
    }
    // Alle Zeilen neu rendern
    for l in 0..160i32 {
        m.ppu.render_line_now(&m.bus, l);
    }
    let mut rgb = Vec::with_capacity(240 * 160 * 3);
    for &w in m.fb() {
        let r = (w & 0x1f) as u8; let g = ((w >> 5) & 0x1f) as u8; let b = ((w >> 10) & 0x1f) as u8;
        rgb.push(r << 3); rgb.push(g << 3); rgb.push(b << 3);
    }
    std::fs::File::create(&a[3]).unwrap().write_all(&rgb).unwrap();
    println!("done -> {} (frames={}, patched DISPCNT={:04x} BGCNT={:04x?} WIN0H={:04x})",
        a[3], frames, dispcnt, bgcnt, win0h);
}
