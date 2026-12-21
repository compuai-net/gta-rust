//! driver.rs -- native Rust-API orchestration (Rust rewrite of
//! gba-emulator/src/core/gba.cpp `gba_run`, the old `gba.h` C-API core).
//!
//! Phase 6: the C-API boundary ("GUI sees only gba.h") becomes a crate
//! boundary -- UIs (CLI, later GUI) consume `gba-core` publicly and only
//! through this module plus `Machine`. Diagnostic side effects (cart:,
//! sav:, ewram test:, savestate:, dump: lines) and the env-gated hooks
//! (GBA_TRACE_INSTR, GBA_HEARTBEAT, GBA_DUMP_MEM) are reproduced with the
//! exact C++ formats so golden-adjacent tooling keeps working.
//!
//! NOT ported yet (C++ diagnostics, Windows-debug specific): GBA_CORRUPT_WATCH
//! (ring-buffer corruption watchdog) -- add on demand.

use std::io::Write;
use std::time::Instant;

use crate::debuglog::DebugGuard;
use crate::machine::{Machine, SavOpts, K_FB_H, K_FB_W};
use crate::ppu::K_FRAME_CYCLES;
use crate::trace::{classify_mem, TraceInfo, TraceSink};

/// C++ `gba::Config`.
#[derive(Debug, Clone)]
pub struct Config {
    pub rom_path: String,
    /// frames to run (default 60).
    pub frames: u32,
    /// 0 = frames * 280_896 cycle budget.
    pub max_cycles: u32,
    pub trace_path: String,
    pub dump_ewram: bool,
    /// empty -> <rom_path>.sav.
    pub sav_path: String,
    /// ""/auto = sniff; else sram/flash/eeprom4k/eeprom8k/none.
    pub save_type: String,
    pub sav_size: u32,
    pub save_state_path: String,
    pub load_state_path: String,
    pub bench: bool,
    /// Real GBA BIOS image path ("" = BIOS-less shim, default).
    pub bios_path: String,
    /// Headless key-injection script, e.g. "30:down:8,60:a:8". Empty = no
    /// keys (default). When non-empty the driver runs frame-by-frame so the
    /// script's press/release edges land on frame boundaries.
    pub key_script: String,
    /// CPU debug guard (debuglog.rs): watch for CPU halt / core errors and
    /// dump the full state on trigger. Default false = zero overhead.
    pub guard: bool,
    /// Guard dump path. Empty (with guard on) = <rom_path>.dbglog.
    pub guard_path: String,
    /// Soft-freeze threshold in frames (0 = default 240).
    pub guard_freeze: u32,
    /// Spin threshold in same-PC instructions (0 = default 4_000_000).
    pub guard_spin: u64,
    /// Full audio capture: drain the ring per frame and accumulate into
    /// res.audio, so --wav records the WHOLE run instead of only the last
    /// 2 s of the ring. Default false keeps the legacy golden behaviour.
    pub wav_full: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            rom_path: String::new(),
            frames: 60,
            max_cycles: 0,
            trace_path: String::new(),
            dump_ewram: false,
            sav_path: String::new(),
            save_type: String::new(),
            sav_size: 0,
            save_state_path: String::new(),
            load_state_path: String::new(),
            bench: false,
            bios_path: String::new(),
            key_script: String::new(),
            guard: false,
            guard_path: String::new(),
            guard_freeze: 0,
            guard_spin: 0,
            wav_full: false,
        }
    }
}

/// C++ `gba::Result`.
#[derive(Debug, Default)]
pub struct Result {
    pub cycles: u64,
    pub frames: u64,
    /// 240*160 BGR555 framebuffer words.
    pub fb: Vec<u32>,
    /// drained audio ring (48 kHz mono s16).
    pub audio: Vec<i16>,
    pub save_media: String,
    pub save_written: bool,
    pub real_seconds: f64,
    /// Number of failed self-checking test cases (opcode ROMs store
    /// this in STATE+0x14). Non-zero => the CLI/GUI should report failure.
    pub case_fail_count: u32,
}

fn base_name(p: &str) -> String {
    match p.rfind('/') {
        Some(i) => p[i + 1..].to_string(),
        None => p.to_string(),
    }
}

/// GBA key bit masks (raw pressed bits as fed to KEYINPUT, active-low).
pub const KEY_A: u16 = 0x0001;
pub const KEY_B: u16 = 0x0002;
pub const KEY_SELECT: u16 = 0x0004;
pub const KEY_START: u16 = 0x0008;
pub const KEY_RIGHT: u16 = 0x0010;
pub const KEY_LEFT: u16 = 0x0020;
pub const KEY_UP: u16 = 0x0040;
pub const KEY_DOWN: u16 = 0x0080;
pub const KEY_R: u16 = 0x0100;
pub const KEY_L: u16 = 0x0200;

fn key_mask(name: &str) -> Option<u16> {
    Some(match name.to_ascii_lowercase().as_str() {
        "a" => KEY_A,
        "b" => KEY_B,
        "select" => KEY_SELECT,
        "start" => KEY_START,
        "right" => KEY_RIGHT,
        "left" => KEY_LEFT,
        "up" => KEY_UP,
        "down" => KEY_DOWN,
        "r" => KEY_R,
        "l" => KEY_L,
        _ => return None,
    })
}

/// Parse a headless key script: comma-separated `frame:key[:hold]` events
/// (frame = 0-based absolute frame index; hold = frames the key stays
/// pressed, default 8). Returns (press_frame, mask, release_frame) triples.
pub fn parse_key_script(spec: &str) -> std::result::Result<Vec<(u64, u16, u64)>, String> {
    let mut out = Vec::new();
    for ev in spec.split(',').filter(|s| !s.trim().is_empty()) {
        let parts: Vec<&str> = ev.split(':').collect();
        if parts.len() < 2 || parts.len() > 3 {
            return Err(format!("key event '{ev}': want frame:key[:hold]"));
        }
        let frame: u64 = parts[0]
            .trim()
            .parse()
            .map_err(|_| format!("key event '{ev}': bad frame"))?;
        let mask = key_mask(parts[1])
            .ok_or_else(|| format!("key event '{ev}': unknown key '{}'", parts[1]))?;
        let hold: u64 = if parts.len() == 3 {
            parts[2]
                .trim()
                .parse()
                .map_err(|_| format!("key event '{ev}': bad hold"))?
        } else {
            8
        };
        if hold == 0 {
            return Err(format!("key event '{ev}': hold must be >= 1"));
        }
        out.push((frame, mask, frame + hold));
    }
    Ok(out)
}

/// The full run, mirroring C++ `gba_run` step for step. Returns the exit
/// Env-gated raw state dump (IWRAM+EWRAM+VRAM+OAM+Palette+IO), shared by
/// the post-run `GBA_DUMP_MEM` dump and the pre-frame `GBA_DUMP_FRAME`
/// snapshot. IO tail appended after the five memory ranges so older
/// decoders keep their offsets.
fn dump_state(m: &mut crate::machine::Machine, path: &str) {
    let ranges: [(u32, u32); 5] = [
        (0x0300_0000, 0x0000_8000), // IWRAM (32K)
        (0x0200_0000, 0x0004_0000), // EWRAM (256K)
        (0x0600_0000, 0x0001_8000), // VRAM (96K)
        (0x0700_0000, 0x0000_0400), // OAM (1K)
        (0x0500_0000, 0x0000_0400), // Palette (1K)
    ];
    let mut buf: Vec<u8> = Vec::new();
    for &(base, len) in &ranges {
        for off in (0..len).step_by(4) {
            let w = m.bus.read32(base + off, 0, false);
            buf.extend_from_slice(&w.to_le_bytes());
        }
    }
    buf.extend_from_slice(m.bus.io_bytes().get(..0x400).unwrap_or(&[]));
    match std::fs::File::create(path) {
        Ok(mut f) => {
            let _ = f.write_all(&buf);
            eprintln!("dump: wrote {} (IWRAM 32K + EWRAM 256K + IO)", path);
        }
        Err(_) => eprintln!("dump: cannot open {}", path),
    }
}

/// code (0 ok, 1 ROM load failure, 2 EWRAM self-test mismatch, 3 state I/O,
/// 4 bad key script, 5 emulator panic -- guard dump written, 6 guard hard
/// trigger -- dump written) and fills `res` (the C++ out-parameter).
pub fn gba_run(cfg: &Config, res: &mut Result) -> i32 {
    let mut m = Machine::new();
    if !cfg.bios_path.is_empty() && !m.load_bios(&cfg.bios_path) {
        eprintln!("error: cannot load BIOS '{}'", cfg.bios_path);
        return 1;
    }
    let sav = SavOpts {
        path: cfg.sav_path.clone(),
        force_type: cfg.save_type.clone(),
        force_size: cfg.sav_size,
    };
    if !m.boot(&cfg.rom_path, &sav) {
        eprintln!("error: cannot load ROM '{}'", cfg.rom_path);
        return 1;
    }
    m.capture_full = cfg.wav_full;
    let force_valid = !cfg.save_type.is_empty() && cfg.save_type != "auto";

    // --- cartridge header + .sav status (C++ gba.cpp Step 06/11 output) ---
    m.cart.save_type = if m.sav_loaded {
        m.bus.cart_save().media().name().to_string()
    } else if force_valid {
        cfg.save_type.clone()
    } else {
        "auto".to_string()
    };
    if m.sav_loaded {
        let cs = m.bus.cart_save();
        eprintln!(
            "sav: loaded {} (media={} size={})",
            m.sav_path,
            cs.media().name(),
            cs.size()
        );
    }
    if m.cart.valid {
        eprintln!(
            "cart: title=\"{}\" code=\"{}\" size={} save={} checksum={} fixed=0x{:02X}({})",
            m.cart.title_str(),
            m.cart.game_code_str(),
            m.cart.rom_size,
            m.cart.save_type,
            if m.cart.checksum_ok { "OK" } else { "BAD" },
            m.cart.fixed,
            if m.cart.fixed_ok { "OK" } else { "BAD" },
        );
    } else {
        eprintln!("cart: header too small ({} bytes)", m.cart.rom_size);
    }

    // --- trace sink (Step 02) ---
    // The sink lives in a RefCell so the bus trace closure (FnMut, stored in
    // the Bus) can feed it while the driver keeps handle to close() at the
    // end -- the C++ TraceSink* pointer plays exactly this role.
    let trace_cell = std::rc::Rc::new(std::cell::RefCell::new(None::<TraceSink>));
    if !cfg.trace_path.is_empty() {
        let info = TraceInfo {
            rom_name: base_name(&cfg.rom_path),
            frames: cfg.frames,
        };
        match TraceSink::open(&cfg.trace_path, &info) {
            Ok(s) => *trace_cell.borrow_mut() = Some(s),
            Err(_) => {
                eprintln!("warning: cannot open trace file '{}'", cfg.trace_path);
            }
        }
    }
    if trace_cell.borrow().is_some() {
        // C++: trace.mem(mmio ? "MMIO" : "MEM", w, a, s, v, pc) with the
        // 0x04000000..0x04000400 MMIO window.
        let cell = trace_cell.clone();
        m.bus.set_mem_trace(move |t| {
            let kind = classify_mem(t.addr);
            if let Some(sink) = cell.borrow_mut().as_mut() {
                sink.mem(kind, t.is_write, t.addr, t.size, t.val, t.pc);
            }
        });
    }

    // --- scripted Bus self-test (validates trace + memory plumbing) ---
    if cfg.dump_ewram {
        m.bus.write32(0x0200_0000, 0xDEAD_BEEF, 0);
        let got = m.bus.read32(0x0200_0000, 0, true);
        m.bus.write32(0x0200_0004, 0x1234_5678, 0);
        let got2 = m.bus.read32(0x0200_0004, 0, true);
        eprintln!(
            "ewram test: 0xDEADBEEF {}, 0x12345678 {}",
            if got == 0xDEAD_BEEF { "OK" } else { "MISMATCH" },
            if got2 == 0x1234_5678 {
                "OK"
            } else {
                "MISMATCH"
            },
        );
        if got != 0xDEAD_BEEF || got2 != 0x1234_5678 {
            return 2;
        }
    }

    // --- env-gated instruction trace (golden-safe) ---
    // RefCell so the FnMut stored in cpu.trace_instr can keep feeding the
    // sink; the sink flushes on drop.
    if let Ok(ipath) = std::env::var("GBA_TRACE_INSTR") {
        if !ipath.is_empty() {
            let info = TraceInfo {
                rom_name: base_name(&cfg.rom_path),
                frames: cfg.frames,
            };
            if let Ok(sink) = TraceSink::open(&ipath, &info) {
                let sink = std::cell::RefCell::new(sink);
                m.cpu.trace_instr = Some(Box::new(move |pc, _raw, r, cpsr| {
                    sink.borrow_mut().instr(pc, false, cpsr, r)
                }));
            }
        }
    }

    // --- env-gated heartbeat ---
    let hb_every: u64 = std::env::var("GBA_HEARTBEAT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    // --- CPU debug guard (Config.guard) ---
    // Wraps the existing GBA_TRACE_INSTR hook (if any) so both coexist, and
    // is polled once per frame inside the guarded run loop below.
    let guard_cell: Option<std::rc::Rc<std::cell::RefCell<DebugGuard>>> = if cfg.guard {
        let path = if cfg.guard_path.is_empty() {
            format!("{}.dbglog", cfg.rom_path)
        } else {
            cfg.guard_path.clone()
        };
        let mut g = DebugGuard::new(path, base_name(&cfg.rom_path));
        g.set_spin_limit(cfg.guard_spin);
        g.set_freeze_frames(cfg.guard_freeze);
        let cell = std::rc::Rc::new(std::cell::RefCell::new(g));
        // Compose: guard first (region/spin checks), then the env trace sink.
        let mut existing = m.cpu.trace_instr.take();
        let gcell = cell.clone();
        m.cpu.trace_instr = Some(Box::new(move |pc, raw, r, cpsr| {
            gcell.borrow_mut().on_instr(pc, raw, cpsr);
            if let Some(f) = existing.as_mut() {
                f(pc, raw, r, cpsr);
            }
        }));
        Some(cell)
    } else {
        None
    };

    // --- Step 12: --load-state overrides the BIOS-less reset; --frames then
    // runs that many MORE frames from the restored cycle count ---
    let mut base_cycles: u64 = 0;
    if !cfg.load_state_path.is_empty() {
        if let Err(e) = m.load_state_file(&cfg.load_state_path) {
            eprintln!("error: {}", e);
            return 3;
        }
        base_cycles = m.cpu.cycles;
        eprintln!(
            "savestate: loaded {} (resuming at cycle {})",
            cfg.load_state_path, base_cycles
        );
    }

    let budget = base_cycles
        + if cfg.max_cycles != 0 {
            cfg.max_cycles as u64
        } else {
            cfg.frames as u64 * K_FRAME_CYCLES
        };
    // Step 13: wall-clock timing of the emulation loop.
    let t_start = Instant::now();
    let mut rc = 0;
    if let Some(gcell) = guard_cell.clone() {
        // Guarded run: frame-by-frame so the guard can poll after every
        // frame; panics inside the loop are caught and dumped (exit 5).
        let events = if cfg.key_script.is_empty() {
            Vec::new()
        } else {
            match parse_key_script(&cfg.key_script) {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("error: {}", e);
                    return 4;
                }
            }
        };
        let mut f = base_cycles / K_FRAME_CYCLES;
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut rc = 0;
            while f * K_FRAME_CYCLES < budget {
                for &(press_f, mask, release_f) in &events {
                    if press_f == f {
                        m.bus.set_key(mask, true);
                    }
                    if release_f == f {
                        m.bus.set_key(mask, false);
                    }
                }
                let end = ((f + 1) * K_FRAME_CYCLES).min(budget);
                m.run_to_cycle(end, hb_every);
                if cfg.wav_full {
                    m.ring.drain_into(&mut res.audio);
                }
                f += 1;
                // Bind first: the if-let temporary would keep the RefMut
                // alive through the body (-> double-borrow panic).
                let trigger = gcell.borrow_mut().poll(&mut m);
                if let Some((hard, reason)) = trigger {
                    let path = gcell.borrow().out_path().to_string();
                    gcell.borrow_mut().dump(&mut m, &reason);
                    if hard {
                        eprintln!("guard: HARD trigger -- {reason} (see {path})");
                        rc = 6;
                        break;
                    } else {
                        eprintln!("guard: soft trigger -- {reason} (see {path})");
                    }
                }
            }
            rc
        }));
        match caught {
            Ok(r) => rc = r,
            Err(payload) => {
                let msg = payload
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_string())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "<non-string panic payload>".to_string());
                let path = gcell.borrow().out_path().to_string();
                eprintln!("guard: emulator PANIC: {msg}");
                gcell.borrow_mut().dump(&mut m, &format!("panic: {msg}"));
                eprintln!("guard: dump written to {path}");
                rc = 5;
            }
        }
    } else if cfg.key_script.is_empty() && !cfg.wav_full {
        m.run_to_cycle(budget, hb_every);
    } else if cfg.key_script.is_empty() {
        // --wav-full: frame-chunked so the ring can be drained per frame
        // (a single run_to_cycle(budget) would let the 2 s ring fill and
        // the pump stall, losing the head of the tune).
        let mut f = base_cycles / K_FRAME_CYCLES;
        while f * K_FRAME_CYCLES < budget {
            let end = ((f + 1) * K_FRAME_CYCLES).min(budget);
            m.run_to_cycle(end, hb_every);
            m.ring.drain_into(&mut res.audio);
            f += 1;
        }
    } else {
        // Headless input: run frame-by-frame so key press/release edges land
        // exactly on frame boundaries (the ROM polls KEYINPUT at vblank).
        let events = match parse_key_script(&cfg.key_script) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("error: {}", e);
                return 4;
            }
        };
        let mut f = base_cycles / K_FRAME_CYCLES;
        while f * K_FRAME_CYCLES < budget {
            for &(press_f, mask, release_f) in &events {
                if press_f == f {
                    m.bus.set_key(mask, true);
                }
                if release_f == f {
                    m.bus.set_key(mask, false);
                }
            }
            // Env-gated pre-frame state snapshot (GBA_DUMP_FRAME=<path>:<frame>):
            // dump the VRAM/OAM/IO state exactly as the next frame renders it.
            if let Ok(spec) = std::env::var("GBA_DUMP_FRAME") {
                if let Some((path, frame)) = spec.rsplit_once(':') {
                    if frame.parse::<u64>().map_or(false, |want| want == f as u64) {
                        dump_state(&mut m, path);
                    }
                }
            }
            let end = ((f + 1) * K_FRAME_CYCLES).min(budget);
            m.run_to_cycle(end, hb_every);
            if cfg.wav_full {
                m.ring.drain_into(&mut res.audio);
            }
            f += 1;
        }
    }
    let real_seconds = t_start.elapsed().as_secs_f64();
    let cycles = m.cpu.cycles;

    // --- env-gated raw memory dump (IWRAM+EWRAM+VRAM+OAM+Palette+IO) ---
    if let Ok(dpath) = std::env::var("GBA_DUMP_MEM") {
        if !dpath.is_empty() {
            dump_state(&mut m, &dpath);
        }
    }

    // --- Step 12: --save-state writes the full machine state after the run ---
    if !cfg.save_state_path.is_empty() {
        match m.save_state_file(&cfg.save_state_path) {
            Ok(()) => eprintln!(
                "savestate: wrote {} ({} cycles)",
                cfg.save_state_path, m.cpu.cycles
            ),
            Err(e) => eprintln!("error: {}", e),
        }
    }

    // --- Step 11: auto-save on clean exit when the cart media was written ---
    res.save_media = m.bus.cart_save().media().name().to_string();
    if m.bus.cart_save().dirty() {
        res.save_written = m.bus.cart_save().save_file(&m.sav_path);
        if res.save_written {
            eprintln!("sav: wrote {} (media={})", m.sav_path, res.save_media);
        }
    }
    // Surface any out-of-bounds EEPROM accesses. Real games never trigger
    // this; non-zero would mean save data was addressed beyond 8 KiB.
    let (oob_w, oob_r) = m.bus.cart_save().eeprom_oob();
    if oob_w + oob_r > 0 {
        eprintln!(
            "warn: {} EEPROM write(s) / {} read(s) beyond 8 KiB -- save data may be lost",
            oob_w, oob_r
        );
    }

    // Framebuffer: the PPU's 240x160 RGB555 words (Step 06).
    res.fb = m.fb().to_vec();
    debug_assert_eq!(res.fb.len(), K_FB_W * K_FB_H);
    if cfg.wav_full {
        // Per-frame drains already accumulated everything; flush the
        // remaining sub-frame tail (<= 1 frame of samples).
        m.ring.drain_into(&mut res.audio);
    } else {
        m.ring.drain(&mut res.audio);
    }
    if let Some(mut t) = trace_cell.borrow_mut().take() {
        t.close();
    }
    res.cycles = cycles;
    res.frames = res.cycles / K_FRAME_CYCLES;
    res.real_seconds = real_seconds;
    // Self-checking opcode ROMs: surface the ROM verdict (STATE+0x14
    // fail_count) so the CLI/GUI can exit non-zero when cases failed.
    // 0x02000300 is the opcode-test STATE base; a non-opcode ROM leaves
    // this word at whatever the game wrote (harmless: only the CLI/GUI
    // opt-in check reads it, and real games never write 0x02000300).
    {
        const STATE: u32 = 0x0200_0300;
        let num = m.bus.read32(STATE, 0, false);
        // Only treat it as a verdict when the ROM claims >0 cases and a
        // plausible fail count; avoids misreading a real game's EWRAM.
        let fail = m.bus.read32(STATE + 0x14, 0, false);
        if num > 0 && num <= 0x10000 && fail <= num {
            res.case_fail_count = fail;
        }
    }
    rc
}

/// Convenience wrapper (the C++ out-parameter `res` becomes a returned tuple).
pub fn run(cfg: &Config) -> (i32, Result) {
    let mut res = Result::default();
    let rc = gba_run(cfg, &mut res);
    (rc, res)
}
