//! paltrace: Byte-Dump der palette-relevanten Regionen fuer den Crash-Intro-
//! Copyright-Uebergang. Layout (identisch zum mGBA-Gegenstueck paltrace.c):
//!   0x0000  DISPCNT u16 LE
//!   0x0002  1024 B  Palette  0x05000000..0x05000400 (byte-wise)
//!   0x0402  4096 B  IWRAM    0x03007000..0x03008000
//!   0x1402  4096 B  EWRAM    0x02000000..0x02001000
//!   0x2402  514  B  ROM-Quelle 0x08619f54..0x0861a156 (DMA#3-Quelle)
//! usage: paltrace <rom> <bios> <out.bin> <frames>
use gba_core::machine::{Machine, SavOpts};

const PAL: u32 = 0x0500_0000;
const IWR: u32 = 0x0300_7000;
const EWR: u32 = 0x0200_0000;
const ROMSRC: u32 = 0x0861_9f54;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 5 { eprintln!("usage: paltrace <rom> <bios> <out.bin> <frames>"); std::process::exit(2); }
    let mut m = Machine::new();
    assert!(m.load_bios(&a[2]), "bios load failed");
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot(&a[1], &sav), "boot failed");
    let frames: u64 = a[4].parse().unwrap();
    for _ in 0..frames { m.run_frame(); }

    let mut buf: Vec<u8> = vec![0u8; 0x2402 + 514];
    let d = m.bus.read16(0x0400_0000, 0, false);
    buf[0] = (d & 0xff) as u8; buf[1] = (d >> 8) as u8;
    for i in 0..1024u32 { buf[0x0002 + i as usize] = m.bus.read8(PAL + i, 0, false); }
    for i in 0..4096u32 { buf[0x0402 + i as usize] = m.bus.read8(IWR + i, 0, false); }
    for i in 0..4096u32 { buf[0x1402 + i as usize] = m.bus.read8(EWR + i, 0, false); }
    for i in 0..514u32 { buf[0x2402 + i as usize] = m.bus.read8(ROMSRC + i, 0, false); }
    std::fs::write(&a[3], &buf).unwrap();
    println!("paltrace: frames={} DISPCNT={:04x} cycles={} -> {}", frames, d, m.cpu.cycles, a[3]);
}
