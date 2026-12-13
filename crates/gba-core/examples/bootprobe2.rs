//! Targeted boot-screen probe #2: multiboot-path diagnosis.
//! usage: bootprobe2 <rom> <bios> <out.txt> [checkpoints...]
use gba_core::machine::{Machine, SavOpts};
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 {
        eprintln!("usage: bootprobe2 <rom> <bios> <out.txt> [checkpoints...]");
        std::process::exit(2);
    }
    let rom = &a[1];
    let bios = &a[2];
    let out = &a[3];
    let cps: Vec<u64> = if a.len() > 4 {
        a[4..].iter().map(|s| s.parse().unwrap()).collect()
    } else {
        vec![2, 5, 10, 30, 60, 100, 150, 200, 265, 300]
    };

    let mut m = Machine::new();
    assert!(m.load_bios(bios), "bios load failed");
    let sav = SavOpts {
        path: "/dev/null".into(),
        ..Default::default()
    };
    assert!(m.boot(rom, &sav), "boot failed");

    let log: std::rc::Rc<std::cell::RefCell<Vec<String>>> =
        std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    {
        let log = log.clone();
        let cnt = std::cell::Cell::new([0u64; 6]);
        // 0=vcrd 1=keyinput 2=palette-w 3=mbflag 4=tilemap-w 5=dispcnt-w
        m.bus.set_mem_trace(move |mt| {
            let mut c = cnt.get();
            let a0 = mt.addr;
            if a0 == 0x0400_0006 && !mt.is_write {
                c[0] += 1;
                if c[0] <= 30 {
                    log.borrow_mut()
                        .push(format!("  VCRD {:04x} pc={:08x} n={}", mt.val, mt.pc, c[0]));
                }
            } else if a0 == 0x0400_0130 && !mt.is_write {
                c[1] += 1;
                if c[1] <= 60 {
                    log.borrow_mut().push(format!(
                        "  KIN  val={:04x} pc={:08x} n={}",
                        mt.val, mt.pc, c[1]
                    ));
                }
            } else if mt.is_write && (0x0500_0000..0x0500_0400).contains(&a0) {
                c[2] += 1;
                if c[2] <= 80 {
                    log.borrow_mut().push(format!(
                        "  PALW a={:08x} v={:04x} sz={} pc={:08x}",
                        a0,
                        mt.val & 0xFFFF,
                        mt.size,
                        mt.pc
                    ));
                }
            } else if a0 == 0x0300_7f1c {
                c[3] += 1;
                if c[3] <= 40 {
                    log.borrow_mut().push(format!(
                        "  MBF  {} val={:02x} pc={:08x}",
                        if mt.is_write { "W" } else { "R" },
                        mt.val & 0xFF,
                        mt.pc
                    ));
                }
            } else if mt.is_write && (0x0600_4000..0x0600_8000).contains(&a0) {
                c[4] += 1;
                if c[4] <= 40 {
                    log.borrow_mut()
                        .push(format!("  TMAP a={:08x} pc={:08x}", a0, mt.pc));
                }
            } else if mt.is_write && a0 == 0x0400_0000 {
                c[5] += 1;
                log.borrow_mut().push(format!(
                    "  DISP a={:08x} v={:04x} pc={:08x}",
                    a0,
                    mt.val & 0xFFFF,
                    mt.pc
                ));
            }
            cnt.set(c);
        });
    }

    let mut txt = std::fs::File::create(out).unwrap();
    let fcyc: u64 = 280_896;
    for &f in &cps {
        m.run_to_cycle(f.saturating_mul(fcyc), 0);
        let rd16 = |m: &mut Machine, ad: u32| m.bus.read16(ad, 0, false);
        let rd32 = |m: &mut Machine, ad: u32| m.bus.read32(ad, 0, false);
        let mb = m.bus.read8(0x0300_7f1c, 0, false);
        let kin = m.bus.read16(0x0400_0130, 0, false);
        // tilemap nonzero count (BG0 tilemap at VRAM+0x4000, 32x32 hwords)
        let mut tmap_nz = 0usize;
        let mut tmap_first = String::new();
        for i in 0..(32 * 32) {
            let v = m.bus.read16(0x0600_4000 + (i as u32) * 2, 0, false);
            if v != 0 {
                tmap_nz += 1;
                if tmap_first.is_empty() {
                    tmap_first = format!("idx{}={:04x}", i, v);
                }
            }
        }
        let pal0: Vec<String> = (0..4)
            .map(|i| format!("{:04x}", m.bus.read16(0x0500_0000 + i as u32 * 2, 0, false)))
            .collect();
        writeln!(txt, "== frame {} (cycles={})", f, m.cpu.cycles).unwrap();
        writeln!(
            txt,
            "  r15={:08x} r7={:08x} r13={:08x} ime={}",
            m.cpu.r[15], m.cpu.r[7], m.cpu.r[13], m.cpu.ime
        )
        .unwrap();
        writeln!(txt, "  MB_FLAG={:02x} KEYINPUT={:04x}", mb, kin).unwrap();
        writeln!(
            txt,
            "  DISPCNT={:04x} VCOUNT={} BG0HOFS={:04x}",
            rd16(&mut m, 0x0400_0000),
            rd16(&mut m, 0x0400_0006),
            rd16(&mut m, 0x0400_0010)
        )
        .unwrap();
        writeln!(
            txt,
            "  DMA0 SAD={:08x} DAD={:08x} CNT_L={} CNT_H={:04x}",
            rd32(&mut m, 0x0400_00B0),
            rd32(&mut m, 0x0400_00B4),
            rd16(&mut m, 0x0400_00B8),
            rd16(&mut m, 0x0400_00BA)
        )
        .unwrap();
        writeln!(
            txt,
            "  DMA3 SAD={:08x} DAD={:08x} CNT_L={} CNT_H={:04x}",
            rd32(&mut m, 0x0400_00D4),
            rd32(&mut m, 0x0400_00D8),
            rd16(&mut m, 0x0400_00DC),
            rd16(&mut m, 0x0400_00DE)
        )
        .unwrap();
        writeln!(
            txt,
            "  PAL[0..4]={} TMAP nz={} {}",
            pal0.join(","),
            tmap_nz,
            tmap_first
        )
        .unwrap();
        // framebuffer PNG
        let mut fb = Vec::with_capacity(240 * 160 * 3);
        for &w in m.fb() {
            let r = (w & 0x1f) as u8;
            let g = ((w >> 5) & 0x1f) as u8;
            let b = ((w >> 10) & 0x1f) as u8;
            fb.push(r << 3 | r >> 2);
            fb.push(g << 3 | g >> 2);
            fb.push(b << 3 | b >> 2);
        }
        let png = format!("/workspace/.tmp/emibios/bp2_f{}.rgb", f);
        std::fs::write(&png, &fb).unwrap();
        for line in log.borrow_mut().drain(..) {
            writeln!(txt, "{}", line).unwrap();
        }
    }
    writeln!(txt, "DONE").unwrap();
}
