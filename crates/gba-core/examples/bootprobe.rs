//! Boot-screen diagnostic probe (emibios --bios runs).
//! usage: cargo run -p gba-core --release --example bootprobe -- \
//!   <rom> <bios> <out.rgb> <out.txt> <frames...>
//! Renders the framebuffer at each listed frame count and dumps MMIO/palette/
//! VRAM-tilemap/IWRAM-scratch state per frame.
use gba_core::machine::{Machine, SavOpts};
use gba_core::ppu;
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 5 {
        eprintln!("usage: bootprobe <rom> <bios> <out.rgb> <out.txt> [frames...]");
        std::process::exit(2);
    }
    let rom = &a[1];
    let bios = &a[2];
    let out_rgb = &a[3];
    let out_txt = &a[4];
    let frames: Vec<u64> = if a.len() > 5 {
        a[5..].iter().map(|s| s.parse().unwrap()).collect()
    } else {
        vec![10, 30, 60, 90, 265]
    };

    let mut m = Machine::new();
    if !m.load_bios(bios) {
        eprintln!("bios load failed");
        std::process::exit(1);
    }
    let sav = SavOpts {
        path: "/dev/null".into(),
        ..Default::default()
    };
    if !m.boot(rom, &sav) {
        eprintln!("boot failed");
        std::process::exit(1);
    }

    let mut rgb = std::fs::File::create(out_rgb).unwrap();
    let mut txt = std::fs::File::create(out_txt).unwrap();
    // MMIO/palette write trace (ground truth of what emibios writes and
    // when). Buffered per frame, flushed into txt before the frame header.
    let log: std::rc::Rc<std::cell::RefCell<Vec<String>>> =
        std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    {
        let log = log.clone();
        let counter = std::cell::Cell::new(0usize);
        m.bus.set_mem_trace(move |mt| {
            let a0 = mt.addr;
            if a0 == 0x0400_0006 && !mt.is_write {
                log.borrow_mut().push(format!(
                    "  VCRD val={:04x} pc={:08x} n={}",
                    mt.val,
                    mt.pc,
                    counter.get()
                ));
                counter.set(counter.get() + 1);
                return;
            }
            if mt.is_write && counter.get() < 50_000_000 {
                counter.set(counter.get() + 1);
                let a = mt.addr;
                let io = (0x0400_0000..0x0400_0400).contains(&a)
                    || (0x0500_0000..0x0500_0200).contains(&a)
                    || a == 0x0400_0006;
                if a == 0x0400_0006 && !mt.is_write {
                    log.borrow_mut().push(format!(
                        "  VCRD val={:04x} pc={:08x} c={}",
                        mt.val,
                        mt.pc,
                        counter.get()
                    ));
                } else if io {
                    log.borrow_mut().push(format!(
                        "  MMIO W a={:08x} v={:08x} sz={} pc={:08x}",
                        a, mt.val, mt.size, mt.pc
                    ));
                }
            }
        });
    }
    // instruction trace (capped), for flow analysis
    let itrace: std::rc::Rc<std::cell::RefCell<std::fs::File>> = std::rc::Rc::new(
        std::cell::RefCell::new(std::fs::File::create(format!("{}.instr", out_txt)).unwrap()),
    );
    {
        let itrace = itrace.clone();
        let counter = std::cell::Cell::new(0u64);
        m.cpu.trace_instr = Some(Box::new(move |pc, _raw, _r, _cpsr| {
            if counter.get() < 2_000_000 {
                counter.set(counter.get() + 1);
                use std::io::Write;
                let _ = writeln!(itrace.borrow_mut(), "{:08x}", pc);
            }
        }));
    }
    let mut prev = 0u64;
    for &f in &frames {
        while prev < f {
            m.run_frame();
            prev += 1;
        }
        // framebuffer (RGB555 words -> RGB888 bytes)
        let mut buf = Vec::with_capacity(240 * 160 * 3);
        for &w in m.fb() {
            let r = (w & 0x1f) as u8;
            let g = ((w >> 5) & 0x1f) as u8;
            let b = ((w >> 10) & 0x1f) as u8;
            buf.push(r << 3);
            buf.push(g << 3);
            buf.push(b << 3);
        }
        rgb.write_all(&buf).unwrap();

        let rd16 = |m: &mut Machine, ad: u32| m.bus.read16(ad, 0, false);
        let rd32 = |m: &mut Machine, ad: u32| m.bus.read32(ad, 0, false);
        // mid-frame VCOUNT sample: half a frame after the boundary
        m.run_to_cycle(m.cpu.cycles + ppu::K_FRAME_CYCLES / 2, 0);
        let vmid = m.bus.read16(0x0400_0006, 0, false);
        writeln!(
            txt,
            "  MIDFRAME VCOUNT={} DISPSTAT={:04x} pc={:08x}",
            vmid,
            m.bus.read16(0x0400_0004, 0, false),
            m.cpu.r[15]
        )
        .unwrap();
        writeln!(itrace.borrow_mut(), "==FRAME {}", f).unwrap();
        for line in log.borrow_mut().drain(..) {
            writeln!(txt, "{}", line).unwrap();
        }
        writeln!(txt, "== frame {}", f).unwrap();
        writeln!(
            txt,
            " cycles={} r15={:08x} r13={:08x} ime={}",
            m.cpu.cycles, m.cpu.r[15], m.cpu.r[13], m.cpu.ime
        )
        .unwrap();
        writeln!(
            txt,
            " DISPCNT={:04x} DISPSTAT={:04x} VCOUNT={}",
            rd16(&mut m, 0x0400_0000),
            rd16(&mut m, 0x0400_0004),
            rd16(&mut m, 0x0400_0006)
        )
        .unwrap();
        writeln!(
            txt,
            " BG0CNT={:04x} BG1CNT={:04x} BG2CNT={:04x}",
            rd16(&mut m, 0x0400_0008),
            rd16(&mut m, 0x0400_000A),
            rd16(&mut m, 0x0400_000C)
        )
        .unwrap();
        writeln!(
            txt,
            " BG0HOFS={:04x} BG0VOFS={:04x}",
            rd16(&mut m, 0x0400_0010),
            rd16(&mut m, 0x0400_0012)
        )
        .unwrap();
        writeln!(txt, " POSTFLG={:04x}", rd16(&mut m, 0x0400_0208)).unwrap();
        for (ch, base) in [(0u32, 0x0400_00B0u32), (3, 0x0400_00D0)] {
            writeln!(
                txt,
                " DMA{} SAD={:08x} DAD={:08x} CNT_L={:04x} CNT_H={:04x}",
                ch,
                rd32(&mut m, base),
                rd32(&mut m, base + 4),
                rd16(&mut m, base + 8),
                rd16(&mut m, base + 10)
            )
            .unwrap();
        }
        let mut pal = String::new();
        for i in 0..24 {
            pal.push_str(&format!("{:04x} ", rd16(&mut m, 0x0500_0000 + 2 * i)));
        }
        writeln!(txt, " PAL[0..24]: {}", pal).unwrap();
        // tilemap at VRAM+0x4000 (SCREEN_BASE)
        let mut tm = String::new();
        for i in 0..64 {
            tm.push_str(&format!("{:04x} ", rd16(&mut m, 0x0600_4000 + 2 * i)));
        }
        writeln!(txt, " TILEMAP[0..64]: {}", tm).unwrap();
        // VRAM tile data checksum (0x6000000..0x6004000, 16K words)
        let mut ck: u32 = 0;
        let mut nz = 0usize;
        for i in 0..(0x4000 / 4) {
            let w = rd32(&mut m, 0x0600_0000 + 4 * i);
            ck = ck.wrapping_mul(16777619) ^ w;
            if w != 0 {
                nz += 1;
            }
        }
        writeln!(txt, " VRAM tiledata: nonzero_words={} fnv={:08x}", nz, ck).unwrap();
        // IWRAM scratch regions
        let mut iw = String::new();
        let regions: [(u32, usize); 4] = [
            (0x0300_0800, 8),
            (0x0300_1200, 8),
            (0x0300_1400, 8),
            (0x0300_1600, 8),
        ];
        for (base, n) in regions {
            for i in 0..n {
                iw.push_str(&format!("{:08x} ", rd32(&mut m, base + 4 * i as u32)));
            }
            iw.push_str("| ");
        }
        writeln!(txt, " IWRAM scratch: {}", iw).unwrap();
    }
    rgb.flush().unwrap();
    txt.flush().unwrap();
    eprintln!("probe done");
}
