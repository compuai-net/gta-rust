//! Dump an EWRAM window after running a ROM with BIOS.
//! usage: ewramdump <rom> <bios> <out.txt> <start_hex> <len_hex> <frames>
use gba_core::machine::{Machine, SavOpts};
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let rom = &a[1];
    let bios = &a[2];
    let out = &a[3];
    let start = u32::from_str_radix(&a[4], 16).unwrap();
    let len = u32::from_str_radix(&a[5], 16).unwrap();
    let frames: u64 = a[6].parse().unwrap();
    let mut m = Machine::new();
    assert!(m.load_bios(bios));
    let sav = SavOpts {
        path: "/dev/null".into(),
        ..Default::default()
    };
    assert!(m.boot(rom, &sav));
    m.run_to_cycle(frames * 280_896, 0);
    let mut txt = std::fs::File::create(out).unwrap();
    let c = &m.cpu;
    writeln!(
        txt,
        "DISPCNT={:04x} thumb={} cpsr={:08x}",
        m.bus.read16(0x0400_0000, 0, false),
        c.thumb,
        c.cpsr
    )
    .unwrap();
    writeln!(txt, "r0={:08x} r1={:08x} r2={:08x} r3={:08x} r4={:08x} r6={:08x} r8={:08x} sp={:08x} lr={:08x} pc={:08x}",
        c.r[0], c.r[1], c.r[2], c.r[3], c.r[4], c.r[6], c.r[8], c.r[13], c.r[14], c.r[15]).unwrap();
    for row in (0..len / 16).map(|i| start + i * 16) {
        let words: Vec<String> = (0..4)
            .map(|k| format!("{:08x}", m.bus.read32(row + k * 4, 0, false)))
            .collect();
        writeln!(
            txt,
            "{:08x}: {} {} {} {}",
            row, words[0], words[1], words[2], words[3]
        )
        .unwrap();
    }
    txt.flush().unwrap();
    println!("done -> {}", out);
}
