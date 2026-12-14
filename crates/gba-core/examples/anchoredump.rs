//! anchoredump: ereignis-verankertes Vollzustands-Dump fuer Crash-Intro-Analyse.
//!
//! Anker = der Frame, in dem DISPCNT Bit10 (0x0400, BG2-Affine) erstmals gesetzt ist
//! (der "UNIVERSAL-Logo"-Szenen-Start). Bei Anker + Anker-1 + Anker+100 wird der
//! vollstaendige Zustand gedumpt; zusaetzlich ein Fenster-CSV mit Regions-Hashes
//! (relativ zum Anker) fuer den First-Divergence-Vergleich gegen mGBA.
//!
//! usage: anchoredump <rom> <bios> <outdir> [maxframes=900]
//! Layout je <name>.bin (164960 B):
//!   0x00000..0x00060  Display-IO 0x04000000..0x04000060 als 48xu16 LE
//!   0x00060..0x00460  Palette  0x05000000..0x05000400 (1024 B, byte-wise)
//!   0x00460..0x18460  VRAM     0x06000000..0x06018000 (96K, byte-wise)
//!   0x18460..0x28460  EWRAM    0x02000000..0x02010000 (64K, byte-wise)  <- Decode-Staging
use gba_core::machine::{Machine, SavOpts};
use gba_core::texwatch::fnv1a64;
use std::io::Write;

const IO_OFF: usize = 0x0000;
const PAL_OFF: usize = 0x0060;
const VRAM_OFF: usize = 0x0460;
const EWRAM_OFF: usize = 0x18460;
const TOTAL: usize = 0x28460;

fn dump_state(m: &mut Machine) -> Vec<u8> {
    let mut buf: Vec<u8> = vec![0u8; TOTAL];
    for i in 0..48u32 {
        let v = m.bus.read16(0x0400_0000 + i * 2, 0, false);
        buf[IO_OFF + i as usize * 2] = (v & 0xff) as u8;
        buf[IO_OFF + i as usize * 2 + 1] = (v >> 8) as u8;
    }
    for addr in (0x0500_0000u32..0x0500_0400) {
        buf[PAL_OFF + (addr - 0x0500_0000) as usize] = m.bus.read8(addr, 0, false);
    }
    let vr = m.bus.vram_bytes();
    buf[VRAM_OFF..VRAM_OFF + 0x18000].copy_from_slice(&vr[..0x18000.min(vr.len())]);
    for addr in (0x0200_0000u32..0x0201_0000) {
        buf[EWRAM_OFF + (addr - 0x0200_0000) as usize] = m.bus.read8(addr, 0, false);
    }
    buf
}

fn hashes(m: &mut Machine) -> (u64, u64, u64, u64) {
    let vr = m.bus.vram_bytes();
    let td = fnv1a64(&vr[..0xA000.min(vr.len())]);
    let tm = fnv1a64(&vr[0xA000.min(vr.len())..0xE000.min(vr.len())]);
    let mut pal = Vec::with_capacity(0x400);
    for addr in (0x0500_0000u32..0x0500_0400) { pal.push(m.bus.read8(addr, 0, false)); }
    let ph = fnv1a64(&pal);
    let mut ew = Vec::with_capacity(0x10000);
    for addr in (0x0200_0000u32..0x0201_0000) { ew.push(m.bus.read8(addr, 0, false)); }
    let eh = fnv1a64(&ew);
    (td, tm, ph, eh)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 { eprintln!("usage: anchoredump <rom> <bios> <outdir> [maxframes]"); std::process::exit(2); }
    let rom = &a[1]; let bios = &a[2]; let outdir = &a[3];
    let maxframes: u64 = a.get(4).map(|s| s.parse().unwrap()).unwrap_or(900);
    std::fs::create_dir_all(outdir).unwrap();

    let mut m = Machine::new();
    assert!(m.load_bios(bios), "bios load failed");
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot(rom, &sav), "boot failed");

    let mut anchor: Option<u64> = None;
    let mut window: Vec<(i64, u64, u64, u64, u64, u64)> = Vec::new(); // (relframe, cyc, td, tm, pal, ew)
    let win_lo = 0i64; let win_hi = 12i64; // relframe -2..+12 (anchor=relframe 2)

    for frame in 0..maxframes {
        m.run_frame();
        let cyc = m.cpu.cycles;
        let dcnt = m.bus.read16(0x0400_0000, 0, false);
        let (td, tm, ph, eh) = hashes(&mut m);

        if anchor.is_none() && dcnt == 0x0541 {
            anchor = Some(frame);
            // onset-1 ist schon vorbei; wir dumpen onset JETZT + onset+100 spaeter.
            let buf = dump_state(&mut m);
            std::fs::File::create(format!("{}/onset.bin", outdir)).unwrap().write_all(&buf).unwrap();
            println!("ANCHOR frame={} cycles={} DISPCNT={:04x} -> onset.bin", frame, cyc, dcnt);
        }
        if let Some(af) = anchor {
            let rel = frame as i64 - af as i64;
            if rel >= win_lo && rel <= win_hi {
                window.push((rel, cyc, td, tm, ph, eh));
            }
            if frame == af + 100 {
                let buf = dump_state(&mut m);
                std::fs::File::create(format!("{}/onset100.bin", outdir)).unwrap().write_all(&buf).unwrap();
                println!("ONSET+100 frame={} cycles={} DISPCNT={:04x} -> onset100.bin", frame, cyc,
                    m.bus.read16(0x0400_0000, 0, false));
                break;
            }
        }
    }

    let mut csv = std::fs::File::create(format!("{}/window.csv", outdir)).unwrap();
    writeln!(csv, "relframe,cycles,td_hash,tm_hash,pal_hash,ewram_hash").unwrap();
    for (rel, cyc, td, tm, ph, eh) in &window {
        writeln!(csv, "{},{},{:016x},{:016x},{:016x},{:016x}", rel, cyc, td, tm, ph, eh).unwrap();
    }
    match anchor {
        Some(af) => println!("done -> {} (anchor frame {}, window {} rows)", outdir, af, window.len()),
        None => println!("done -> {} (NO ANCHOR within {} frames)", outdir, maxframes),
    }
}
