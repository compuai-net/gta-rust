//! castdbg -- capture the transition into the Castlevania runaway/halt.
//!
//! stepdbg shows the CPU spending ~47% of steps in an absorbing runaway state
//! (exec zeros in unmapped space, SP in cart). The first ~2 steps are a benign
//! boot NOP-slide (0x07fffff8 -> 0x08000000), so we must NOT latch on those.
//!
//! Strategy: keep a ring buffer of recent instructions. On an anomalous step,
//! `clean_streak` holds the count of immediately-preceding clean steps; if that
//! is >= clean_need we latch (the real transition, not the boot artifact). We
//! snapshot the ring (lead-up) at latch, then run a tail to confirm the state
//! is absorbing.
//!
//! usage: castdbg <rom> [--scan N] [--tail N] [--ring K] [--clean N] [--win N]
use gba_core::machine::{Machine, SavOpts};
use gba_core::disasm::{arm_disasm, thumb_disasm};

#[derive(Clone, Copy)]
struct Entry {
    step: u64,
    cycle: u64,
    addr: u32,
    raw: u32,
    thumb: bool,
    sp: u32,
    lr: u32,
    cpsr: u32,
    anom: bool,
    dis: [u8; 38],
    dlen: usize,
}

fn region_name(a: u32) -> &'static str {
    match a {
        0x0000_0000..=0x0000_037F => "BIOS",
        0x0200_0000..=0x0203_FFFF => "EWRAM",
        0x0300_0000..=0x0300_7FFF => "IWRAM",
        0x0400_0000..=0x0400_03FF => "IO",
        0x0500_0000..=0x0500_03FF => "PAL",
        0x0600_0000..=0x0601_7FFF => "VRAM",
        0x0700_0000..=0x0700_03FF => "OAM",
        0x0800_0000..=0x0DFF_FFFF => "CART",
        _ => "UNMAP",
    }
}
fn is_code(a: u32, cart_end: u32) -> bool {
    matches!(region_name(a), "IWRAM" | "EWRAM") || (0x0800_0000..cart_end).contains(&a)
}
fn sp_ok(sp: u32) -> bool {
    (0x0300_0000..0x0300_8000).contains(&sp) || (0x0200_0000..0x0204_0000).contains(&sp)
}
fn anomaly(addr: u32, sp: u32, cart_end: u32, thumb: bool) -> Option<&'static str> {
    if addr == 0 { return Some("pc==0"); }
    if !sp_ok(sp) { return Some("SP outside WRAM"); }
    if !thumb && (addr & 1) != 0 { return Some("ARM odd PC"); }
    // BIOS-less bridge: every SWI first enters the shim at 0x00000008
    // (`mov pc, lr`) and the native service runs alongside -- executing in
    // the BIOS region is therefore LEGITIMATE here, not an anomaly.
    if addr < 0x0000_0400 { return None; }
    if is_code(addr, cart_end) { return None; }
    match region_name(addr) {
        "CART" => Some("exec past ROM end"),
        "UNMAP" => Some("exec UNMAP"),
        _ => Some("exec IO/VRAM/OAM/PAL"),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = args.get(1).cloned().expect("usage: castdbg <rom> [--scan N] [--tail N] [--ring K] [--clean N] [--win N]");
    let mut scan: u64 = 2_500_000;
    let mut tail: u64 = 1500;
    let mut ring_k: usize = 96;
    let mut clean_need: u64 = 500;
    let mut win: u32 = 20;
    let mut latch_in: Option<(u32, u32)> = None;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--scan"  => { scan = args.get(i+1).and_then(|s| s.parse().ok()).unwrap_or(scan); i += 2; }
            "--tail"  => { tail = args.get(i+1).and_then(|s| s.parse().ok()).unwrap_or(tail); i += 2; }
            "--ring"  => { ring_k = args.get(i+1).and_then(|s| s.parse().ok()).unwrap_or(ring_k as usize).clamp(8, 4096); i += 2; }
            "--clean" => { clean_need = args.get(i+1).and_then(|s| s.parse().ok()).unwrap_or(clean_need); i += 2; }
            "--win"   => { win = args.get(i+1).and_then(|s| s.parse().ok()).unwrap_or(win); i += 2; }
            "--latch-in" => {
                let s = args.get(i+1).and_then(|x| u32::from_str_radix(x.trim_start_matches("0x"), 16).ok());
                let e = args.get(i+2).and_then(|x| u32::from_str_radix(x.trim_start_matches("0x"), 16).ok());
                if let (Some(s), Some(e)) = (s, e) { latch_in = Some((s, e)); }
                i += 3;
            }
            _ => i += 1,
        }
    }

    let mut m = Machine::new();
    if !m.boot(&rom, &SavOpts { path: "/dev/null".into(), ..Default::default() }) {
        eprintln!("castdbg: boot() failed for {}", rom);
        std::process::exit(1);
    }

    let cart_end = 0x0800_0000u32.wrapping_add(m.cart.rom_size as u32);
    let mut ring: Vec<Entry> = Vec::with_capacity(ring_k);
    let mut ring_pos = 0usize;
    let mut clean_streak: u64 = 0;
    let mut step: u64 = 0;
    let mut latched = false;
    let mut latch_step: u64 = 0;
    let mut latch_reason = String::new();
    let mut latch_ring: Vec<Entry> = Vec::new();
    let mut tail_anom = 0u64;
    let mut tail_steps = 0u64;
    // Milestones: DISPCNT transitions, VCOUNT cycling proof, first anomalies.
    let mut last_dc: u16 = u16::MAX;
    let mut dc_trans: Vec<(u64, u16)> = Vec::new();
    let mut vc_samples: Vec<(u64, u16)> = Vec::new();
    let mut first_unmap: Option<u64> = None;
    let mut first_badsp: Option<u64> = None;
    let mut first_sync: Option<u64> = None;

    while step < scan {
        let thumb = m.cpu.thumb;
        let addr = m.cpu.r[15].wrapping_sub(8);
        let sp = m.cpu.r[13];
        let lr = m.cpu.r[14];
        let cpsr = m.cpu.cpsr;

        let (raw, dis) = if thumb {
            let hw = m.bus.read16(addr, addr, false) as u32;
            let hw2 = if (hw >> 11) == 0x1E { m.bus.read16(addr.wrapping_add(2), addr, false) as u32 } else { 0 };
            (hw, thumb_disasm(addr, hw, hw2))
        } else {
            let w = m.bus.read32(addr, addr, false);
            (w, arm_disasm(addr, w))
        };
        let db = dis.as_bytes();
        let dlen = db.len().min(38);
        let mut dbuf = [0u8; 38];
        dbuf[..dlen].copy_from_slice(&db[..dlen]);

        let mut a = anomaly(addr, sp, cart_end, thumb);
        if a.is_none() && (0x0000_0100..0x0000_0400).contains(&addr) && raw == 0 {
            // Executing zero words in the upper shim space: never legitimate
            // (vectors/stubs there are non-zero); a NOP-slide through them is
            // the runaway signature.
            a = Some("exec BIOS zeros");
        }
        let anom = a.is_some();

        let dc = m.bus.read16(0x0400_0000, 0, false);
        if dc != last_dc && dc_trans.len() < 16 { dc_trans.push((step, dc)); }
        last_dc = dc;
        if step % 100_000 == 0 {
            vc_samples.push((step, m.bus.read16(0x0400_0006, 0, false)));
        }
        if first_unmap.is_none() && region_name(addr) == "UNMAP" { first_unmap = Some(step); }
        if first_badsp.is_none() && !sp_ok(sp) { first_badsp = Some(step); }
        if first_sync.is_none() && (0x080B_C7BE..=0x080B_C7D2).contains(&addr) { first_sync = Some(step); }

        let e = Entry { step, cycle: m.cpu.cycles, addr, raw, thumb, sp, lr, cpsr, anom, dis: dbuf, dlen };
        if ring.len() < ring_k { ring.push(e); } else { ring[ring_pos] = e; }
        ring_pos = (ring_pos + 1) % ring.len().max(1);

        // Range latch: fire as soon as PC enters the requested address range.
        if !latched {
            if let Some((s, e)) = latch_in {
                if addr >= s && addr <= e {
                    latched = true;
                    latch_step = step;
                    latch_reason = format!("PC entered [{:08x}..{:08x}]", s, e);
                    let n = ring.len();
                    for idx in 0..n { latch_ring.push(ring[(ring_pos + idx) % n]); }
                }
            }
        }
        // Latch check BEFORE resetting clean_streak.
        if !latched && anom && clean_streak >= clean_need {
            latched = true;
            latch_step = step;
            latch_reason = a.unwrap_or("?").to_string();
            // Snapshot ring in chronological order (oldest first).
            let n = ring.len();
            for idx in 0..n { latch_ring.push(ring[(ring_pos + idx) % n]); }
        }
        if anom { clean_streak = 0; } else { clean_streak += 1; }

        let cost = m.cpu.step(&mut m.bus);
        if cost == 0 { break; }
        m.ppu.step(&mut m.bus, cost);
        m.bus.step_timers(cost);
        step += 1;

        if latched {
            tail_steps += 1;
            if anom { tail_anom += 1; }
            if tail_steps >= tail { break; }
        }
    }

    // ---------------- report ----------------
    println!("=== castdbg: {} ===", rom);
    println!("\n--- milestones ---");
    for (s, v) in &dc_trans {
        println!("  step {:>9}: DISPCNT -> {:04x} (LCD {})", s, v, if v & 0x80 != 0 { "ON" } else { "OFF" });
    }
    if let Some(s) = first_sync { println!("  step {:>9}: first VCOUNT-sync loop @0x080bc7be..d2", s); }
    if let Some(s) = first_unmap { println!("  step {:>9}: FIRST exec UNMAP", s); }
    if let Some(s) = first_badsp { println!("  step {:>9}: FIRST SP outside WRAM", s); }
    print!("  VCOUNT samples (every 100k steps):");
    for (s, v) in &vc_samples { print!("  [{}:{}]", s, v); }
    println!();
    if !latched {
        println!("No sustained anomaly latched within {} steps.", step);
    } else {
        println!("LATCH at step {} (cycle {}): {}  [preceded by >= {} clean steps]",
            latch_step, m.cpu.cycles, latch_reason, clean_need);
        let pct = tail_anom as f64 * 100.0 / tail_steps.max(1) as f64;
        println!("tail {} steps: {} anomalous ({:.1}%) -> {}", tail_steps, tail_anom, pct,
            if tail_anom * 10 > tail_steps * 9 { "ABSORBING (confirmed runaway)" } else { "TRANSIENT?" });
        println!("\n--- ring buffer (last {} steps up to & incl. the latch) ---", latch_ring.len());
        println!("{:>8} {:>10}  {:<6} {:>8} {} {:>8}  {:<38}| {:>11} {:>11}",
            "step", "cycle", "region", "addr", "md", "raw", "disasm", "sp", "lr");
        for e in &latch_ring {
            let md = if e.thumb { "T" } else { "A" };
            let dis = std::str::from_utf8(&e.dis[..e.dlen]).unwrap_or("?");
            let mark = if e.anom { " <== ANOM" } else { "" };
            println!("{:>8} {:>10}  {:<6} {:08x} {} {:08x}  {:<38}| sp={:08x} lr={:08x} cpsr={:08x}{}",
                e.step, e.cycle, region_name(e.addr), e.addr, md, e.raw, dis, e.sp, e.lr, e.cpsr, mark);
        }
    }

    let pc = m.cpu.r[15].wrapping_sub(8);
    let dc = m.bus.read16(0x0400_0000, 0, false);
    let vc = m.bus.read16(0x0400_0006, 0, false);
    println!("\n--- final state @ step {} ---", step);
    println!("pc={:08x} ({})  thumb={}  cpsr={:08x}", pc, region_name(pc), m.cpu.thumb, m.cpu.cpsr);
    println!("DISPCNT={:04x} (LCD {})  VCOUNT={}", dc, if dc & 0x80 != 0 {"ON"} else {"OFF"}, vc);
    println!("r0..r15:");
    for (i, v) in m.cpu.r.iter().enumerate() { println!("  r{:>2} = {:08x}", i, v); }

    println!("\n--- IWRAM overlay dump 030017a0..030018d8 ---");
    let mut a = 0x0300_17a0u32;
    while a < 0x0300_18d8 {
        let w = m.bus.read32(a, a, false);
        println!("  {:08x}: {:08x}", a, w);
        a = a.wrapping_add(4);
    }
    println!("\n--- stack dump 03007ee0..03007f10 ---");
    let mut a = 0x0300_7ee0u32;
    while a < 0x0300_7f10 {
        let w = m.bus.read32(a, a, false);
        println!("  {:08x}: {:08x}", a, w);
        a = a.wrapping_add(4);
    }

    println!("\n--- disasm window around final pc {:08x} (+/- {} bytes) ---", pc, win);
    let mut a = pc.wrapping_sub(win) & !if m.cpu.thumb {1u32}else{3u32};
    let end = pc.wrapping_add(win);
    while a <= end {
        if m.cpu.thumb {
            let hw = m.bus.read16(a, a, false) as u32;
            println!("  {:08x}: {:04x}  {}", a, hw, thumb_disasm(a, hw, 0));
            a = a.wrapping_add(2);
        } else {
            let w = m.bus.read32(a, a, false);
            println!("  {:08x}: {:08x}  {}", a, w, arm_disasm(a, w));
            a = a.wrapping_add(4);
        }
    }
}
