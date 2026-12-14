//! texrig -- Texture-Load Debug-Rig CLI.
//!
//! Laedt ein ROM (mit emibios-BIOS) und ueberwacht alle Textur-relevanten
//! Speicheraktivitaeten: DMA-Uploads nach VRAM/PALETTE/OAM (mit Range,
//! Transferzaehler, Pre/Post-Hashes), CPU-Writes in diese Regionen und
//! DISPCNT-Aenderungen. Pro Frame wird ein CSV-Datensatz geschrieben
//! (Upload-Volumen je Region + Regions-Hashes fuer Change-Detection).
//!
//! usage: texrig <rom> <bios> <out.log> <frames> [--csv out.csv] [--watch LO-HI] [--hash]
//!   --csv PATH     per-frame CSV (frame,cycles,bytes je Region,Hashes)
//!   --watch LO-HI  zusaetzlich Hexdumps bei DMA/ Writes in Range [LO,HI)
//!   --hash         VRAM/PALETTE-Regions-Hashes pro Frame in CSV+Log
//!   --no-cpu        CPU-WRITE-Zeilen unterdruecken (zaehlen nur CSV-Total)',
//!
//! Beispiel (Crash Bandicoot XS, Intro-Rauschen f300..f900):
//!   texrig /workspace/romrun/crash.gba \
//!     crates/gba-tests/bios/emibios_gba_bios.bin /tmp/texrig.log 900 \
//!     --csv /tmp/texrig.csv --hash
use gba_core::machine::{Machine, SavOpts};
use gba_core::texwatch::{Event, FrameStats, Region, fnv1a64};
use std::io::Write;

fn hexdump(bus: &mut Machine, base: u32, len: u32) -> String {
    let mut out = String::new();
    for row in (0..len).step_by(16) {
        out.push_str(&format!("      {:08x}:", base + row));
        for col in row..(row + 16).min(len) {
            let b = bus.bus.read8(base + col, 0, false);
            out.push_str(&format!(" {:02x}", b));
        }
        out.push('\n');
    }
    out
}

fn timing_name(t: u8) -> &'static str {
    match t {
        0 => "imm",
        1 => "vblank",
        2 => "hblank",
        3 => "spec",
        _ => "?",
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 5 {
        eprintln!("usage: texrig <rom> <bios> <out.log> <frames> [--csv out.csv] [--watch LO-HI] [--hash]");
        std::process::exit(2);
    }
    let rom = a[1].clone();
    let bios = a[2].clone();
    let log_path = a[3].clone();
    let frames: u64 = a[4].parse().unwrap();
    let mut csv_path: Option<String> = None;
    let mut watch: Option<(u32, u32)> = None;
    let mut do_hash = false;
    let mut no_cpu = false;
    let mut i = 5;
    while i < a.len() {
        match a[i].as_str() {
            "--csv" => { csv_path = Some(a[i + 1].clone()); i += 2; }
            "--watch" => {
                let parts: Vec<&str> = a[i + 1].split('-').collect();
                let parse_hex = |s: &str| u32::from_str_radix(s.trim_start_matches("0x").trim_start_matches("0X"), 16).unwrap();
                watch = Some((parse_hex(parts[0]), parse_hex(parts[1])));
                i += 2;
            }
            "--hash" => { do_hash = true; i += 1; }
            "--no-cpu" => { no_cpu = true; i += 1; }
            x => { eprintln!("unknown arg {}", x); std::process::exit(2); }
        }
    }

    let mut m = Machine::new();
    assert!(m.load_bios(&bios), "bios load failed");
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot(&rom, &sav), "boot failed");
    m.bus.texwatch_enable();

    let mut log = std::fs::File::create(&log_path).unwrap();
    let mut csv = csv_path.as_ref().map(|p| std::fs::File::create(p).unwrap());
    if let Some(c) = csv.as_mut() {
        writeln!(c, "frame,cycles,tiledata_b,tilemap_b,vramother_b,pal_b,oam_b,dma_n,cpu_w,dcnt_w,dispcnt,td_hash,tm_hash,pal_hash").unwrap();
    }
    writeln!(log, "# texrig: {} + {} frames={}{}", rom, bios, frames,
        if do_hash { " (--hash)" } else { "" }).unwrap();

    let mut total_stats = FrameStats::default();
    let mut log_lines: u64 = 0;
    const LOG_CAP: u64 = 400_000;
    let mut prev_td = 0u64; let mut prev_tm = 0u64; let mut prev_pal = 0u64;

    for frame in 0..frames {
        m.run_frame();
        let cyc_end = m.cpu.cycles;
        let events = m.bus.texwatch_take();
        let mut st = FrameStats::default();
        for e in &events { st.absorb(e); }
        total_stats.dma_tiledata_bytes += st.dma_tiledata_bytes;
        total_stats.dma_tilemap_bytes += st.dma_tilemap_bytes;
        total_stats.dma_vramother_bytes += st.dma_vramother_bytes;
        total_stats.dma_palette_bytes += st.dma_palette_bytes;
        total_stats.dma_oam_bytes += st.dma_oam_bytes;
        total_stats.dma_count += st.dma_count;
        total_stats.cpu_writes += st.cpu_writes;
        total_stats.dispcnt_writes += st.dispcnt_writes;
        total_stats.last_dispcnt = st.last_dispcnt;

        // Regions-Hashes (Change-Detection)
        let (td_hash, tm_hash, pal_hash) = if do_hash {
            let td = fnv1a64(&m.bus.vram_bytes()[0x0000..0x0A000]);
            let tm = fnv1a64(&m.bus.vram_bytes()[0x0A000..0x0E000]);
            let mut pal = Vec::with_capacity(0x400);
            for addr in (0x0500_0000u32..0x0500_0400) { pal.push(m.bus.read8(addr, 0, false)); }
            let ph = fnv1a64(&pal);
            (td, tm, ph)
        } else { (0, 0, 0) };

        if let Some(c) = csv.as_mut() {
            writeln!(c, "{},{},{},{},{},{},{},{},{},{},{:04x},{:016x},{:016x},{:016x}",
                frame, cyc_end, st.dma_tiledata_bytes, st.dma_tilemap_bytes,
                st.dma_vramother_bytes, st.dma_palette_bytes, st.dma_oam_bytes,
                st.dma_count, st.cpu_writes, st.dispcnt_writes, st.last_dispcnt,
                td_hash, tm_hash, pal_hash).unwrap();
        }

        if log_lines >= LOG_CAP { continue; }

        // Event-Logs
        let watch_hit = |lo: u32, hi: u32| -> bool {
            if let Some((wl, wh)) = watch { lo < wh && wl < hi } else { false }
        };
        for e in &events {
            if log_lines >= LOG_CAP {
                writeln!(log, "# ... LOG CAP REACHED ({LOG_CAP} lines), rest truncated").unwrap();
                log_lines = LOG_CAP;
                break;
            }
            match e {
                Event::Dma(d) => {
                    if d.dst_region == Region::Other && !watch_hit(d.dst_lo, d.dst_hi) {
                        continue; // Ziel ausserhalb VRAM/Palette/OAM -> nicht texturrelevant
                    }
                    writeln!(log, "F={:04} C={:>10} DMA ch={} src={:08x}->dst={:08x} n={}x{}B timing={} repeat={} region={} [ {:08x}..{:08x} ) pre={:016x} post={:016x} src={} srcrange=[{:08x}..{:08x})",
                        frame, cyc_end, d.ch, d.src, d.dst, d.transfers, d.unit,
                        timing_name(d.timing), if d.repeat { "Y" } else { "n" },
                        d.dst_region.name(), d.dst_lo, d.dst_hi,
                        d.dst_hash_pre, d.dst_hash_post,
                        if d.src_hash == 0 { "-" } else { "ok" }, d.src_lo, d.src_hi).unwrap();
                    log_lines += 1;
                    if let Some((wl, wh)) = watch {
                        if watch_hit(d.dst_lo, d.dst_hi) {
                            let dump_len = 64u32.min(wh - wl);
                            writeln!(log, "      watch [ {:08x}..{:08x} ) POST:", wl, wh).unwrap();
                            log.write_all(hexdump(&mut m, wl, dump_len).as_bytes()).unwrap();
                            log_lines += 1;
                        }
                    }
                    if d.dst_hash_pre != d.dst_hash_post && d.dst_hash_pre != 0 {
                        writeln!(log, "      ^ CHANGED (pre!=post)").unwrap();
                        log_lines += 1;
                    }
                }
                Event::Cpu(c) => {
                    if no_cpu { continue; }
                    writeln!(log, "F={:04} C={:>10} CPU pc={:08x} W{} a={:08x} v={:08x} {}",
                        frame, cyc_end, c.pc, c.size, c.addr, c.val, c.region.name()).unwrap();
                    log_lines += 1;
                    if let Some((wl, _wh)) = watch {
                        if watch_hit(c.addr, c.addr + u32::from(c.size)) {
                            writeln!(log, "      watch POST:").unwrap();
                            log.write_all(hexdump(&mut m, wl, 32).as_bytes()).unwrap();
                            log_lines += 1;
                        }
                    }
                }
                Event::DispCnt(d) => {
                    writeln!(log, "F={:04} C={:>10} DISPCNT={:04x}", frame, cyc_end, d.val).unwrap();
                    log_lines += 1;
                }
            }
        }

        // CSV-Hash-Spalten: Change-Marker ins Log wenn --hash und Region sich aenderte
        if do_hash && log_lines < LOG_CAP {
            if td_hash != prev_td { writeln!(log, "F={:04} HASH tiledata CHANGED {:016x} -> {:016x}", frame, prev_td, td_hash).unwrap(); log_lines += 1; }
            if tm_hash != prev_tm { writeln!(log, "F={:04} HASH tilemap  CHANGED {:016x} -> {:016x}", frame, prev_tm, tm_hash).unwrap(); log_lines += 1; }
            if pal_hash != prev_pal { writeln!(log, "F={:04} HASH palette  CHANGED {:016x} -> {:016x}", frame, prev_pal, pal_hash).unwrap(); log_lines += 1; }
            prev_td = td_hash; prev_tm = tm_hash; prev_pal = pal_hash;
        }
    }

    let dropped = m.bus.texwatch_dropped();
    writeln!(log, "# --- totals over {} frames ---", frames).unwrap();
    writeln!(log, "# DMA uploads: tiledata={} B  tilemap={} B  vramother={} B  palette={} B  oam={} B  (count={})",
        total_stats.dma_tiledata_bytes, total_stats.dma_tilemap_bytes, total_stats.dma_vramother_bytes,
        total_stats.dma_palette_bytes, total_stats.dma_oam_bytes, total_stats.dma_count).unwrap();
    writeln!(log, "# CPU texture writes: {}   DISPCNT writes: {} (last={:04x})",
        total_stats.cpu_writes, total_stats.dispcnt_writes, total_stats.last_dispcnt).unwrap();
    if dropped > 0 { writeln!(log, "# WARNING: {} events dropped (capacity)", dropped).unwrap(); }
    log.flush().unwrap();
    println!("texrig done: log={}{}", log_path, csv_path.map(|p| format!(" csv={}", p)).unwrap_or_default());
    println!("totals: tiledata={}B tilemap={}B pal={}B oam={}B dma={} cpu_w={} dispcnt_w={} dropped={}",
        total_stats.dma_tiledata_bytes, total_stats.dma_tilemap_bytes, total_stats.dma_palette_bytes,
        total_stats.dma_oam_bytes, total_stats.dma_count, total_stats.cpu_writes,
        total_stats.dispcnt_writes, dropped);
}
