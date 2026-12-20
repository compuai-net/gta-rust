//! debuglog -- generic CPU debug logger for the gta-rust core.
//!
//! Unlike the game-specific `crashlog` example, this module is wired into the
//! driver and protects ANY ROM run. The `DebugGuard` watches the processor
//! for the states that mean "the CPU halted or the core saw an error" and
//! writes a full CPU dump to a log file when one is detected:
//!
//! Triggers (hard = stop the run, soft = dump once and continue):
//!   HARD  panic inside the emulation loop (captured by the driver's
//!         `catch_unwind`; the reason string is "panic: ...")
//!   HARD  CPU spin: the same PC executed `spin_limit` instructions in a row
//!         (runaway loop signature, e.g. the Crash Bandicoot 0x0C spin)
//!   HARD  CPU `halted` (WFI / IntrWait park) for >= 2 frames with no
//!         pending IRQs (IE & IF == 0) -- nothing can ever wake it
//!   soft  instruction fetch from a non-executable region (MMIO, VRAM, OAM,
//!         palette, undocumented gaps): dumped once, the run continues --
//!         the core demonstrably recovers from such windows (Zelda Minish
//!         Cap passes ~9k of them during boot while the unguarded run boots
//!         fine and its instruction trace is byte-identical), so a single
//!         dead fetch is an observation, not a verdict. Count + first PC
//!         land in the dump.
//!   soft  framebuffer unchanged for `freeze_frames` consecutive frames
//!         (watchdog; noisy by nature -- a deliberately static title screen
//!         looks identical -- so the default is a generous 240 frames)
//!
//! Dump contents: trigger reason, cycle/frame counters, full register bank +
//! CPSR/mode decode, interrupt state (IE/IF/IME/DISPCNT/VCOUNT/DISPSTAT/
//! POSTFLAG), all 4 DMA channels, timers 0-3, the unimplemented-SWI log
//! (`Cpu::swi_unimpl`), a disassembled instruction ring (last 4096), recent
//! error notes, and hex dumps of the stack window, the IWRAM SWI work area
//! and the code window at the current PC.
//!
//! Configuration (driver `Config` / gba-cli flags):
//!   --guard                 enable (log path defaults to <rom>.dbglog)
//!   --guard-log PATH        enable + explicit path
//!   --guard-freeze N        soft-freeze threshold in frames (default 240)
//!   --guard-spin N          spin threshold in instructions (default 4M)
//!
//! Exit codes added by the guard: 5 = emulator panic (dump written),
//! 6 = hard guard trigger (dump written).

use crate::disasm::{arm_disasm, thumb_disasm};
use crate::machine::Machine;
use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;

/// Instruction ring capacity (entries kept for the dump).
pub const RING_CAP: usize = 4096;
/// Recent error-note capacity.
const ERR_CAP: usize = 64;
/// Unimplemented-SWI log capacity (mirrors `Cpu::swi_unimpl`).
const SWI_LOG_CAP: usize = 256;
/// Default soft-freeze threshold: 240 frames (~4 s) of a byte-identical
/// framebuffer. Deliberately generous -- static title screens are common.
pub const DEFAULT_FREEZE_FRAMES: u32 = 240;
/// Default spin threshold: 4M instructions executing the exact same PC.
pub const DEFAULT_SPIN_LIMIT: u64 = 4_000_000;

/// One ring entry: the fetched instruction.
#[derive(Copy, Clone)]
struct Instr {
    pc: u32,
    raw: u32,
    thumb: bool,
}

/// The guard. Off = zero cost: the driver only creates it when `--guard`.
pub struct DebugGuard {
    out_path: String,
    rom: String,
    ring: VecDeque<Instr>,
    errors: VecDeque<String>,
    // spin detection
    last_pc: u32,
    spin_run: u64,
    spin_limit: u64,
    // freeze detection
    freeze_frames: u32,
    fb_init: bool,
    fb_hash: u64,
    fb_stale: u32,
    soft_reported: bool,
    // halted detection
    halted_run: u32,
    // dead-fetch observation (soft): count + first PC + one-shot report
    dead_fetches: u64,
    first_dead_pc: Option<u32>,
    dead_reported: bool,
    dead_pending: bool,
    // sticky hard trigger (set by on_instr, surfaced by poll)
    hard: Option<String>,
}

impl DebugGuard {
    /// Create a guard. `out_path` is where dumps are written (one file,
    /// overwritten per dump -- a run produces at most a handful).
    pub fn new(out_path: impl Into<String>, rom: impl Into<String>) -> Self {
        DebugGuard {
            out_path: out_path.into(),
            rom: rom.into(),
            ring: VecDeque::with_capacity(RING_CAP),
            errors: VecDeque::new(),
            last_pc: 0,
            spin_run: 0,
            spin_limit: DEFAULT_SPIN_LIMIT,
            freeze_frames: DEFAULT_FREEZE_FRAMES,
            fb_init: false,
            fb_hash: 0,
            fb_stale: 0,
            soft_reported: false,
            halted_run: 0,
            dead_fetches: 0,
            first_dead_pc: None,
            dead_reported: false,
            dead_pending: false,
            hard: None,
        }
    }

    /// Number of dead (non-executable-region) fetches observed so far.
    pub fn dead_fetch_count(&self) -> u64 {
        self.dead_fetches
    }

    pub fn set_spin_limit(&mut self, n: u64) {
        if n != 0 {
            self.spin_limit = n;
        }
    }

    pub fn set_freeze_frames(&mut self, n: u32) {
        if n != 0 {
            self.freeze_frames = n;
        }
    }

    pub fn out_path(&self) -> &str {
        &self.out_path
    }

    /// Whether a hard trigger is pending (set by `on_instr`, consumed by
    /// `poll`). Exposed for unit tests without a Machine.
    pub fn hard_triggered(&self) -> Option<&str> {
        self.hard.as_deref()
    }

    fn note_error(&mut self, msg: String) {
        if self.errors.len() >= ERR_CAP {
            self.errors.pop_front();
        }
        self.errors.push_back(msg);
    }

    fn set_hard(&mut self, reason: String) {
        if self.hard.is_none() {
            self.hard = Some(reason);
        }
    }

    /// BIOS-less boot artifacts: `Machine::boot` overwrites the reset r[15]
    /// to 0x08000000 (a KNOWN LATENT BUG faithfully reproduced for the
    /// goldens -- see the comment in machine.rs), so the FIRST TWO fetches
    /// of every ROM land on unmapped 0x07fffff8/0x07fffffc and read
    /// OPEN_BUS=0 (andeq NOPs, harmless, deterministic). Those two exact
    /// addresses are whitelisted; any other 0x07xxxxxx fetch is still a
    /// corrupted-control-flow error.
    pub const RESET_ARTIFACT: [u32; 2] = [0x07FF_FFF8, 0x07FF_FFFC];

    /// True when `pc` is a region the GBA CPU legitimately executes from:
    /// BIOS/shim (0x00000000..0x3FF), EWRAM (games occasionally run code
    /// from there), IWRAM, cartridge ROM/flash (0x08..0x0D). Everything else
    /// (MMIO 0x04, palette 0x05, VRAM 0x06, OAM 0x07, 0x0E/0x0F gaps) means
    /// the control flow is corrupted.
    pub fn executable(pc: u32) -> bool {
        (0x0000_0000..0x0000_0400).contains(&pc) // BIOS / BIOS-less shim
            || (0x0200_0000..0x0204_0000).contains(&pc) // EWRAM
            || (0x0300_0000..0x0300_8000).contains(&pc) // IWRAM
            || (0x0800_0000..0x0E00_0000).contains(&pc) // ROM / flash
    }

    /// Per-instruction hook (wire into `Cpu::trace_instr`). Keeps the ring,
    /// checks the fetch region and detects same-PC spin runs.
    pub fn on_instr(&mut self, pc: u32, raw: u32, cpsr: u32) {
        let thumb = cpsr & (1 << 5) != 0;
        if self.ring.len() >= RING_CAP {
            self.ring.pop_front();
        }
        self.ring.push_back(Instr { pc, raw, thumb });

        if !Self::executable(pc) && !Self::RESET_ARTIFACT.contains(&pc) {
            self.dead_fetches += 1;
            if self.first_dead_pc.is_none() {
                self.first_dead_pc = Some(pc);
                self.note_error(format!(
                    "dead fetch: pc={pc:#010x} raw={raw:08x} (first occurrence)"
                ));
            }
            if !self.dead_reported {
                self.dead_reported = true;
                self.dead_pending = true; // soft: dump once, keep running
            }
        }

        if pc == self.last_pc {
            self.spin_run += 1;
        } else {
            self.last_pc = pc;
            self.spin_run = 1;
        }
        if self.spin_run >= self.spin_limit {
            let msg = format!(
                "CPU spin: pc={pc:#010x} executed {} instructions in a row",
                self.spin_run
            );
            self.note_error(msg.clone());
            self.set_hard(msg);
        }
    }

    /// Per-frame poll. Returns `Some((hard, reason))` when a trigger fired:
    /// hard = the driver must stop the run (and dump), soft = dump once and
    /// keep running. Call after every frame, even if `run_to_cycle` bailed
    /// early (a 0-cost step break is itself a halt signature).
    pub fn poll(&mut self, m: &mut Machine) -> Option<(bool, String)> {
        if let Some(r) = self.hard.take() {
            return Some((true, r));
        }

        // --- dead fetch (soft, once per run) ---
        if self.dead_pending {
            self.dead_pending = false;
            let n = self.dead_fetches;
            let pc = self.first_dead_pc.unwrap_or(0);
            return Some((
                false,
                format!("dead fetch from non-executable region pc={pc:#010x} ({n} so far)"),
            ));
        }

        // --- halted-with-nothing-pending ---
        if m.cpu.halted {
            self.halted_run += 1;
            if self.halted_run >= 2 {
                let ie = m.bus.read16(0x0400_0200, 0, false);
                let iff = m.bus.read16(0x0400_0202, 0, false);
                if ie & iff == 0 {
                    self.set_hard(format!(
                        "CPU halted (park/WFI) for {} frames with no pending IRQ (IE={ie:04x}, IF={iff:04x}) -- nothing can wake it",
                        self.halted_run
                    ));
                    return Some((true, self.hard.take().unwrap()));
                }
            }
        } else {
            self.halted_run = 0;
        }

        // --- framebuffer freeze (soft) ---
        let h = fb_hash(m.fb());
        if !self.fb_init {
            self.fb_init = true;
            self.fb_hash = h;
        } else if h == self.fb_hash {
            self.fb_stale += 1;
        } else {
            self.fb_stale = 0;
            self.fb_hash = h;
            self.soft_reported = false;
        }
        if !self.soft_reported && self.fb_stale >= self.freeze_frames {
            self.soft_reported = true;
            let reason = format!(
                "framebuffer unchanged for {} frames (freeze watchdog)",
                self.fb_stale
            );
            self.note_error(reason.clone());
            return Some((false, reason));
        }
        None
    }

    /// Write the full dump to `out_path`. Never panics (best-effort file
    /// write); reports failure on stderr.
    pub fn dump(&mut self, m: &mut Machine, reason: &str) {
        let mut out = String::new();
        // Snapshot everything we need from the CPU first: the MMIO/hexdump
        // helpers below need &mut Machine, so a long-lived &m.cpu borrow
        // would conflict.
        let cycles = m.cpu.cycles;
        let r_snap = m.cpu.r;
        let cpsr = m.cpu.cpsr;
        let mode = m.cpu.mode();
        let ime = m.cpu.ime;
        let halted = m.cpu.halted;
        let ei_pending = m.cpu.ei_pending;
        let intr_flag_word = m.cpu.intr_flag_word;
        let sp_bank_snap = m.cpu.sp_bank[crate::cpu::Cpu::bank_idx(mode) as usize];
        let swi_snap = m.cpu.swi_unimpl.clone();
        let _ = writeln!(
            out,
            "=== gta-rust CPU debug log ===\nrom: {}\nreason: {}\ncycles: {} (frame {})",
            self.rom,
            reason,
            cycles,
            cycles / crate::ppu::K_FRAME_CYCLES as u64
        );

        // --- CPU ---
        let mode_name = match mode {
            0x10 => "USR",
            0x11 => "FIQ",
            0x12 => "IRQ",
            0x13 => "SVC",
            0x17 => "ABT",
            0x1B => "UND",
            0x1F => "SYS",
            _ => "?",
        };
        let _ = writeln!(
            out,
            "\n--- CPU ---\nmode={mode_name} ({mode:#04x}) cpsr={cpsr:08x} T={} I={} F={}\nime={ime}, halted={halted}, ei_pending={ei_pending}, intr_flag_word={intr_flag_word:#06x}",
            (cpsr >> 5) & 1,
            (cpsr >> 7) & 1,
            (cpsr >> 6) & 1,
        );
        for (i, v) in r_snap.iter().enumerate() {
            let role = match i {
                13 => " (sp)",
                14 => " (lr)",
                15 => " (pc+8)",
                _ => "",
            };
            let _ = writeln!(out, "r{i:02} = {v:08x}{role}");
        }
        let _ = writeln!(
            out,
            "sp_bank[mode] = {:08x}",
            sp_bank_snap
        );

        // --- MMIO census ---
        mmio_section(&mut out, m);

        // --- unimplemented SWIs ---
        let _ = writeln!(out, "\n--- unimplemented SWIs ({}/{}) ---", swi_snap.len(), SWI_LOG_CAP);
        let mut hist: BTreeMap<u8, usize> = BTreeMap::new();
        for &(_, num) in swi_snap.iter() {
            *hist.entry(num).or_insert(0) += 1;
        }
        for (num, count) in hist {
            let _ = writeln!(out, "  swi {num:#04x}: {count}x");
        }
        for &(pc, num) in swi_snap.iter().take(16) {
            let _ = writeln!(out, "  first-seen swi {num:#04x} @ r15={pc:#010x}");
        }

        // --- instruction ring ---
        let _ = writeln!(
            out,
            "\n--- instruction ring (last {} fetched) ---",
            self.ring.len()
        );
        for e in self.ring.iter() {
            let d = if e.thumb {
                thumb_disasm(e.pc, e.raw, 0)
            } else {
                arm_disasm(e.pc, e.raw)
            };
            let _ = writeln!(out, "  {:08x}: {:08x}  {}", e.pc, e.raw, d);
        }

        // --- dead-fetch + recent error notes ---
        let _ = writeln!(
            out,
            "\n--- dead fetches: {} (first pc={:#010x}) ---",
            self.dead_fetches,
            self.first_dead_pc.unwrap_or(0)
        );
        if !self.errors.is_empty() {
            let _ = writeln!(out, "--- recent error notes ---");
            for e in self.errors.iter() {
                let _ = writeln!(out, "  {e}");
            }
        }

        // --- hex dumps ---
        let sp = r_snap[13];
        hexdump(&mut out, "stack window (sp-0x40..sp+0x40)", m, sp.wrapping_sub(0x40), 0x80);
        hexdump(&mut out, "IWRAM SWI work area", m, 0x0300_7F00, 0x100);
        let pc = r_snap[15].wrapping_sub(8);
        hexdump(&mut out, "code at pc", m, pc & !3, 0x40);

        match std::fs::write(&self.out_path, out.as_bytes()) {
            Ok(()) => eprintln!("debuglog: wrote {} (reason: {reason})", self.out_path),
            Err(e) => eprintln!("debuglog: cannot write {}: {e}", self.out_path),
        }
    }
}

// ---------------------------------------------------------------------------
// dump helpers
// ---------------------------------------------------------------------------

fn fb_hash(fb: &[u32; 240 * 160]) -> u64 {
    // FNV-1a over every word: cheap + exact enough for stillness detection.
    let mut h: u64 = 0xcbf29ce484222325;
    for w in fb.iter() {
        h ^= (*w as u64) & 0xFF;
        h = h.wrapping_mul(0x100000001b3);
        h ^= ((*w as u64) >> 8) & 0xFF;
        h = h.wrapping_mul(0x100000001b3);
        h ^= ((*w as u64) >> 16) & 0xFF;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn mmio_section(out: &mut String, m: &mut Machine) {
    let dispstat = m.bus.read16(0x0400_0004, 0, false);
    let dispcnt = m.bus.read16(0x0400_0000, 0, false);
    let vcount = m.bus.read16(0x0400_0006, 0, false);
    let ie = m.bus.read16(0x0400_0200, 0, false);
    let iff = m.bus.read16(0x0400_0202, 0, false);
    let ime = m.bus.read16(0x0400_0208, 0, false);
    let post = m.bus.read8(0x0400_0300, 0, false);
    let _ = writeln!(
        out,
        "\n--- MMIO ---\nDISPCNT={dispcnt:04x} DISPSTAT={dispstat:04x} VCOUNT={vcount:04x} POSTFLAG={post:02x}\nIE={ie:04x} IF={iff:04x} IME(reg)={ime:04x}"
    );
    let _ = writeln!(out, "\n--- DMA (4 ch) ---");
    for ch in 0..4u32 {
        let base = 0x0400_00B0 + ch * 12;
        let sar = m.bus.read32(base, 0, false);
        let dad = m.bus.read32(base + 4, 0, false);
        let cl = m.bus.read16(base + 8, 0, false);
        let chi = m.bus.read16(base + 10, 0, false);
        let _ = writeln!(
            out,
            "ch{ch}: SAR={sar:08x} DAD={dad:08x} CNT_L={cl:04x} CNT_H={chi:04x} {}",
            if chi & 0x8000 != 0 { "busy" } else { "idle" }
        );
    }
    let _ = writeln!(out, "\n--- Timers (4) ---");
    for ch in 0..4u32 {
        let base = 0x0400_0100 + ch * 8;
        let data = m.bus.read16(base, 0, false);
        let tm = m.bus.read16(base + 2, 0, false);
        let load = m.bus.read16(base + 4, 0, false);
        let cnt = m.bus.read16(base + 6, 0, false);
        let _ = writeln!(out, "tm{ch}: DATA={data:04x} CTRL={tm:04x} LOAD={load:04x} CNT={cnt:04x}");
    }
}

fn hexdump(out: &mut String, title: &str, m: &mut Machine, base: u32, len: u32) {
    let _ = writeln!(
        out,
        "\n--- {} [{:08x}..{:08x}] ---",
        title,
        base,
        base.wrapping_add(len)
    );
    for off in (0..len).step_by(16) {
        let a = base.wrapping_add(off);
        let mut bytes = [0u8; 16];
        for i in 0..16usize {
            bytes[i] = if off + (i as u32) < len {
                m.bus.read8(a.wrapping_add(i as u32), 0, false)
            } else {
                0
            };
        }
        let hexs: Vec<String> = bytes.iter().map(|b| format!("{:02x}", b)).collect();
        let _ = writeln!(out, "  {:08x}: {}", a, hexs.join(" "));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpu::Cpu;

    // Machine is ~554 KB: every test that constructs one runs on a 64 MB
    // stack thread (the default test-thread stack overflows -- learned the
    // hard way in Phase 5).
    fn with_machine<T: Send + 'static, F: FnOnce(&mut Machine) -> T + Send + 'static>(f: F) -> T {
        let h = std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn(move || {
                let mut m = Machine::new();
                f(&mut m)
            })
            .unwrap();
        match h.join() {
            Ok(v) => v,
            Err(e) => std::panic::resume_unwind(e),
        }
    }

    #[test]
    fn executable_regions() {
        assert!(DebugGuard::executable(0x0800_0000)); // ROM
        assert!(DebugGuard::executable(0x0300_7FFC)); // IWRAM
        assert!(DebugGuard::executable(0x0000_0100)); // BIOS/shim
        assert!(DebugGuard::executable(0x0200_0000)); // EWRAM
        assert!(!DebugGuard::executable(0x0400_0000)); // MMIO
        assert!(!DebugGuard::executable(0x0600_0000)); // VRAM
        assert!(!DebugGuard::executable(0x0700_0000)); // OAM
        assert!(DebugGuard::executable(0x0C0C_0C0C)); // cart region (GEKIO etc.)
        assert!(!DebugGuard::executable(0x0F00_0000)); // undocumented gap
        assert!(!DebugGuard::executable(0x0100_0000)); // undocumented gap
    }

    #[test]
    fn reset_artifacts_are_not_errors() {
        let mut g = DebugGuard::new("/dev/null", "test");
        // The documented BIOS-less boot prefetch window (machine.rs).
        g.on_instr(0x07FF_FFF8, 0x0000_0000, 0x50);
        g.on_instr(0x07FF_FFFC, 0x0000_0000, 0x50);
        assert_eq!(g.hard_triggered(), None);
    }

    #[test]
    fn dead_fetch_is_soft_and_counted() {
        let mut g = DebugGuard::new("/dev/null", "test");
        g.on_instr(0x0800_0000, 0xE1A00000, 0x10);
        assert_eq!(g.hard_triggered(), None);
        g.on_instr(0x0400_0000, 0x0000, 0x10); // fetch from MMIO!
        // soft, not hard
        assert_eq!(g.hard_triggered(), None);
        assert_eq!(g.dead_fetch_count(), 1);
        // further dead fetches only increment the counter
        g.on_instr(0x0600_0000, 0x0000, 0x10);
        assert_eq!(g.dead_fetch_count(), 2);
    }

    #[test]
    fn dead_fetch_reports_once() {
        // poll() without a Machine is not usable for the soft path (it needs
        // fb/halted state), so assert the pending flag flips exactly once.
        let mut g = DebugGuard::new("/dev/null", "test");
        g.on_instr(0x0400_0000, 0, 0x10);
        assert!(g.dead_pending);
        g.dead_pending = false; // simulate poll consuming it
        g.on_instr(0x0400_0004, 0, 0x10);
        assert!(!g.dead_pending, "only the first dead fetch reports");
    }

    #[test]
    fn spin_detection() {
        let mut g = DebugGuard::new("/dev/null", "test");
        g.set_spin_limit(10);
        for _ in 0..9 {
            g.on_instr(0x0800_000C, 0xEAFF_FFFE, 0x10);
        }
        assert_eq!(g.hard_triggered(), None); // 9 < 10
        g.on_instr(0x0800_000C, 0xEAFF_FFFE, 0x10);
        assert!(g.hard_triggered().unwrap().contains("spin"));
    }

    #[test]
    fn ring_capacity_is_bounded() {
        let mut g = DebugGuard::new("/dev/null", "test");
        for i in 0..(RING_CAP + 100) {
            g.on_instr(0x0800_0000 + (i as u32 & 3) * 4, 0, 0x10);
        }
        assert_eq!(g.ring.len(), RING_CAP);
    }

    #[test]
    fn freeze_watchdog_soft_triggers() {
        with_machine(|m| {
            let mut g = DebugGuard::new("/dev/null", "test");
            g.set_freeze_frames(3);
            // Fresh machine fb is all-zero: hash never changes.
            assert_eq!(g.poll(m), None); // init
            assert_eq!(g.poll(m), None); // stale 1
            assert_eq!(g.poll(m), None); // stale 2
            let t = g.poll(m); // stale 3 >= 3
            let (hard, reason) = t.expect("soft freeze trigger");
            assert!(!hard, "freeze must be a soft trigger");
            assert!(reason.contains("framebuffer"));
            // reported exactly once until the fb moves
            assert_eq!(g.poll(m), None);
        });
    }

    #[test]
    fn halted_without_pending_irq_is_hard() {
        with_machine(|m| {
            let mut g = DebugGuard::new("/dev/null", "test");
            m.cpu.halted = true;
            // IE=IF=0 on a fresh machine -> nothing pending.
            let t = g.poll(m); // halted_run=1, no trigger yet
            assert!(t.map(|x| x.0).unwrap_or(false) == false);
            let (hard, reason) = g.poll(m).expect("hard halted trigger");
            assert!(hard);
            assert!(reason.contains("halted"));
        });
    }

    #[test]
    fn dump_writes_file_with_cpu_state() {
        // Platform-neutral: the old hardcoded "/workspace/..." path only
        // exists on the Linux dev VM, not on Windows checkouts.
        let path = std::env::temp_dir()
            .join("guard_test.dbglog")
            .to_string_lossy()
            .into_owned();
        let path_in = path.clone();
        with_machine(move |m| {
            let mut g = DebugGuard::new(path_in, "unit-test");
            g.on_instr(0x0800_0000, 0xE1A0_0000, 0x10);
            g.dump(m, "unit test reason");
        });
        let txt = std::fs::read_to_string(&path).expect("dump file written");
        assert!(txt.contains("gta-rust CPU debug log"));
        assert!(txt.contains("unit test reason"));
        assert!(txt.contains("r15"));
        assert!(txt.contains("instruction ring"));
        assert!(txt.contains("DMA"));
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn unimplemented_swi_is_logged() {
        with_machine(|m| {
            let mut cpu = Cpu::new();
            cpu.svc_call(0xFE, &mut m.bus); // unknown number
            assert_eq!(cpu.swi_unimpl.len(), 1);
            assert_eq!(cpu.swi_unimpl[0].1, 0xFE);
        });
    }
}
