//! SWI-suite probe: register snapshots while the emibios test ROM runs.
//! usage: swiprobe <rom> <bios> <out.txt> [checkpoints(frames)...]
use gba_core::machine::{Machine, SavOpts};
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 {
        eprintln!("usage: swiprobe <rom> <bios> <out.txt> [checkpoints...]");
        std::process::exit(2);
    }
    let rom = &a[1];
    let bios = &a[2];
    let out = &a[3];
    let cps: Vec<u64> = if a.len() > 4 {
        a[4..].iter().map(|s| s.parse().unwrap()).collect()
    } else {
        vec![100, 300, 600, 1200, 2400, 3600]
    };

    let mut m = Machine::new();
    assert!(m.load_bios(bios), "bios load failed");
    let sav = SavOpts {
        path: "/dev/null".into(),
        ..Default::default()
    };
    assert!(m.boot(rom, &sav), "boot failed");

    let mut txt = std::fs::File::create(out).unwrap();
    let fcyc: u64 = 280_896;
    let mut last_f = 0u64;
    for &f in &cps {
        m.run_to_cycle(f.saturating_mul(fcyc), 0);
        let rd16 = |m: &mut Machine, ad: u32| m.bus.read16(ad, 0, false);
        let rd32 = |m: &mut Machine, ad: u32| m.bus.read32(ad, 0, false);
        let dispcnt = rd16(&mut m, 0x0400_0000);
        let vcount = rd16(&mut m, 0x0400_0006);
        let sum0 = rd32(&mut m, 0x0202_6800);
        let sum1 = rd32(&mut m, 0x0202_6804);
        let sum2 = rd32(&mut m, 0x0202_6808);
        let c = &m.cpu;
        writeln!(
            txt,
            "== frame {} ({} cycles, +{}) ==",
            f,
            f * fcyc,
            (f - last_f) * fcyc
        )
        .unwrap();
        writeln!(
            txt,
            "  DISPCNT={:04x} VCOUNT={:04x} summary=[{:08x} {:08x} {:08x}]",
            dispcnt, vcount, sum0, sum1, sum2
        )
        .unwrap();
        writeln!(
            txt,
            "  thumb={} halted={} ime={} cpsr={:08x}",
            c.thumb, c.halted, c.ime, c.cpsr
        )
        .unwrap();
        writeln!(
            txt,
            "  r14_bank(usr/fiq/irq/svc/abt/und)={:08x} {:08x} {:08x} {:08x} {:08x} {:08x}",
            c.r14_bank[0],
            c.r14_bank[1],
            c.r14_bank[2],
            c.r14_bank[3],
            c.r14_bank[4],
            c.r14_bank[5]
        )
        .unwrap();
        writeln!(
            txt,
            "  spsr_bank(usr/fiq/irq/svc/abt/und)={:08x} {:08x} {:08x} {:08x} {:08x} {:08x}",
            c.spsr_bank[0],
            c.spsr_bank[1],
            c.spsr_bank[2],
            c.spsr_bank[3],
            c.spsr_bank[4],
            c.spsr_bank[5]
        )
        .unwrap();
        writeln!(
            txt,
            "  sp_bank(usr/fiq/irq/svc/abt/und)={:08x} {:08x} {:08x} {:08x} {:08x} {:08x}",
            c.sp_bank[0], c.sp_bank[1], c.sp_bank[2], c.sp_bank[3], c.sp_bank[4], c.sp_bank[5]
        )
        .unwrap();
        for row in 0..4 {
            let regs: Vec<String> = (0..4)
                .map(|i| {
                    let n = row * 4 + i;
                    format!("r{n:<2}={:08x}", c.r[n])
                })
                .collect();
            writeln!(txt, "  {}", regs.join(" ")).unwrap();
        }
        txt.flush().unwrap();
        last_f = f;
    }
    println!("done -> {}", out);
}
