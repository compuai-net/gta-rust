//! dbgstate -- the debuggee side: owns the Machine in a worker thread and
//! processes debugger commands sent over a channel. Everything that touches
//! gba-core lives here (single-threaded), the HTTP thread only enqueues.

use gba_core::disasm::{arm_disasm, thumb_disasm};
use crate::api::{MemData, Snapshot};
use gba_core::machine::{Machine, SavOpts};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

/// A debugger command the worker thread executes.
pub enum Cmd {
    /// Step `n` instructions (single-step mode), collecting a trace.
    Step(u64),
    /// Run until `cpu.cycles >= target` (absolute cycle count).
    RunTo(u64),
    /// Run continuously (worker loop); the HTTP thread can never stop this
    /// directly -- only via a Step/RunTo/Quit that re-enters the worker.
    Resume,
    /// Read a memory window [addr, addr+len).
    Mem(u32, u32),
    /// Toggle a watchpoint (addr, mask, enabled).
    Watch(u32, u32, bool),
    /// Toggle a code breakpoint (stop-before at pc).
    Break(u32, bool),
    /// Flush the cartridge save.
    Save,
    /// Snapshot current state (regs/cpsr/pc/cycles/thumb/halted + disasm).
    State,
    /// Last N instructions from the ring buffer.
    Trace(u32),
    /// Best-effort call stack (walk SP-anchored return addresses).
    Stack,
    /// Shut the worker down.
    Quit,
}

/// One traced instruction (ring buffer entry).
#[derive(Debug, Clone)]
pub struct TraceEntry {
    pub seq: u64,
    pub cycle: u64,
    pub pc: u32,
    pub raw: u32,
    pub thumb: bool,
    pub disasm: String,
    pub r: [u32; 16],
    pub cpsr: u32,
}

/// A watchpoint / breakpoint.
#[derive(Debug, Clone, Copy)]
pub struct WatchPoint {
    pub addr: u32,
    pub mask: u32,
    pub enabled: bool,
}

/// Shared debugger state (behind a Mutex so the worker + HTTP can both see
/// the trace ring and watchpoints without the Machine being !Send-safe).
pub struct DbgShared {
    pub trace: Vec<TraceEntry>,
    pub seq: u64,
    pub watch: Vec<WatchPoint>,
    pub bp: Vec<u32>,
    pub paused: bool,
    pub running: bool,
    pub last_stop: Option<String>,
    /// Max trace entries kept (ring buffer cap).
    pub trace_cap: usize,
}

impl DbgShared {
    pub fn new() -> DbgShared {
        DbgShared {
            trace: Vec::new(),
            seq: 0,
            watch: Vec::new(),
            bp: Vec::new(),
            paused: false,
            running: false,
            last_stop: None,
            trace_cap: 4096,
        }
    }
}

/// The debugger session: owns the Machine (worker thread) + shared state.
pub struct Session {
    pub tx: Sender<Cmd>,
    pub shared: Arc<Mutex<DbgShared>>,
    pub rom: String,
    /// Worker-refreshed CPU/PPU snapshot (shared with the HTTP thread).
    pub snap: crate::api::Snap,
    /// Worker-filled memory window for GET /mem (one-shot, see api.rs).
    pub mem: crate::api::MemBuf,
}

impl Session {
    /// Boot a Machine and spawn the worker thread. `bios` may be empty
    /// (BIOS-less boot). Returns the session handle.
    pub fn spawn(rom: &str, bios: &str, save: &str) -> Session {
        let rom_clone = rom.to_string();
        let bios = bios.to_string();
        let save = save.to_string();
        let shared = Arc::new(Mutex::new(DbgShared::new()));
        let (tx, rx) = channel::<Cmd>();
        let sh = shared.clone();
        let snap: crate::api::Snap = Arc::new(Mutex::new(None));
        let mem: crate::api::MemBuf = Arc::new(Mutex::new(None));
        let snap_out = snap.clone();
        let mem_out = mem.clone();
        std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024) // 64 MiB: Machine is ~16 MiB (fb)
            .spawn(move || worker_loop(rom_clone, bios, save, rx, sh, snap_out, mem_out))
            .expect("spawn worker");
        Session {
            tx,
            shared,
rom: rom.to_string(),
            snap,
            mem,
        }
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

/// The worker loop: owns the Machine, processes commands.
fn worker_loop(rom: String, bios: String, save: String, rx: Receiver<Cmd>, shared: Arc<Mutex<DbgShared>>, snap: crate::api::Snap, mem: crate::api::MemBuf) {
    let mut m = Machine::new();
    if !bios.is_empty() && !m.load_bios(&bios) {
        eprintln!("gba-dbg: cannot load BIOS '{}'", bios);
        return;
    }
    let sav = SavOpts {
        path: save,
        ..Default::default()
    };
    if !m.boot(&rom, &sav) {
        eprintln!("gba-dbg: cannot boot ROM '{}'", rom);
        return;
    }
    eprintln!("gba-dbg: booted {} (bios={})", rom, if bios.is_empty() { "none" } else { "yes" });
    refresh_snapshot(&mut m, &snap, &shared);

    let frame_cycles: u64 = 280_896;

    while let Ok(cmd) = rx.recv() {
        match cmd {
            Cmd::Step(n) => {
                let stop = step_n(&mut m, &shared, n);
                refresh_snapshot(&mut m, &snap, &shared);
                set_stop_str(&shared, &stop);
            }
            Cmd::RunTo(target) => {
                let stop = run_to(&mut m, &shared, target);
                refresh_snapshot(&mut m, &snap, &shared);
                set_stop_str(&shared, &stop);
            }
            Cmd::Resume => {
                set_running(&shared, true);
                let mut budget = frame_cycles * 60; // ~1 s of frames
                let mut stop = None;
                while budget > 0 {
                    match rx.try_recv() {
                        Ok(c) => {
                            set_running(&shared, false);
                            match c {
                                Cmd::Quit => {
                                    return;
                                }
                                Cmd::Step(n) => {
                                    stop = Some(step_n(&mut m, &shared, n));
                                }
                                Cmd::RunTo(t) => {
                                    stop = Some(run_to(&mut m, &shared, t));
                                }
                                Cmd::State => {}
                                Cmd::Trace(_) => {}
                                Cmd::Mem(a, l) => {
                                    let _ = (a, l);
                                }
                                Cmd::Watch(a, mk, e) => {
                                    toggle_watch(&shared, a, mk, e);
                                }
                                Cmd::Break(a, e) => {
                                    toggle_bp(&shared, a, e);
                                }
                                Cmd::Save => {
                                    let _ = m.flush_sav();
                                }
                                Cmd::Stack => {}
                                Cmd::Resume => {}
                            }
                            refresh_snapshot(&mut m, &snap, &shared);
                            if let Some(ref s) = stop {
                                set_stop_str(&shared, &s);
                            }
                            break;
                        }
                        Err(_) => {
                            let start = m.cpu.cycles;
                            m.run_to_cycle(start + frame_cycles, 0);
                            budget = budget.saturating_sub(frame_cycles);
                            let pc = m.cpu.r[15].wrapping_sub(8);
                            if hit_bp(&shared, pc) || hit_watch(&shared, &m) {
                                let reason = if hit_bp(&shared, pc) {
                                    format!("breakpoint at 0x{:08x}", pc)
                                } else {
                                    "watchpoint hit".to_string()
                                };
                                stop = Some(reason);
                                set_stop_str(&shared, stop.as_ref().unwrap());
                                break;
                            }
                            if m.cpu.halted {
                                set_stop_str(&shared, "cpu halted");
                                break;
                            }
                        }
                    }
                }
                refresh_snapshot(&mut m, &snap, &shared);
                if stop.is_none() && budget == 0 {
                    set_stop_str(&shared, "resume budget exhausted (~1s)");
                }
                set_running(&shared, false);
            }
            Cmd::Mem(addr, len) => {
                let data = read_mem_window(&mut m, addr, len);
                *mem.lock().unwrap() = Some(data);
            }
            Cmd::Watch(addr, mask, enabled) => {
                toggle_watch(&shared, addr, mask, enabled);
            }
            Cmd::Break(addr, enabled) => {
                toggle_bp(&shared, addr, enabled);
            }
            Cmd::Save => {
                let _ = m.flush_sav();
            }
            Cmd::State => {
                refresh_snapshot(&mut m, &snap, &shared);
            }
            Cmd::Trace(_n) => {}
            Cmd::Stack => {}
            Cmd::Quit => {
                return;
            }
        }
    }
}

/// Step `n` instructions, recording each in the shared trace ring.
/// Returns a stop-reason string (empty if none).
fn step_n(m: &mut Machine, shared: &Arc<Mutex<DbgShared>>, n: u64) -> String {
    let mut stop = String::new();
    for _ in 0..n {
        let pc = m.cpu.r[15].wrapping_sub(8);
        let thumb = m.cpu.thumb;
        let (raw, dis) = fetch_disasm(m, pc, thumb);

        if hit_bp(shared, pc) {
            stop = format!("breakpoint at 0x{:08x}", pc);
            break;
        }
        if hit_watch(shared, m) {
            stop = "watchpoint hit".into();
            break;
        }

        let cost = m.cpu.step(&mut m.bus);
        if cost != 0 {
            m.ppu.step(&mut m.bus, cost);
            m.bus.step_timers(cost);
        }
        let entry = TraceEntry {
            seq: {
                let mut sh = shared.lock().unwrap();
                sh.seq += 1;
                sh.seq
            },
            cycle: m.cpu.cycles,
            pc,
            raw,
            thumb,
            disasm: dis,
            r: m.cpu.r,
            cpsr: m.cpu.cpsr,
        };
        {
            let mut sh = shared.lock().unwrap();
            sh.trace.push(entry);
            if sh.trace.len() > sh.trace_cap {
                let drop = sh.trace.len() - sh.trace_cap;
                sh.trace.drain(0..drop);
            }
        }
        if cost == 0 {
            stop = "cpu step returned 0".into();
            break;
        }
        if m.cpu.halted {
            stop = "cpu halted".into();
            break;
        }
    }
    stop
}

/// Run until `cpu.cycles >= target` (single-shot, no per-step tracing).
fn run_to(m: &mut Machine, _shared: &Arc<Mutex<DbgShared>>, target: u64) -> String {
    let start = m.cpu.cycles;
    if target <= start {
        return "target already reached".into();
    }
    m.run_to_cycle(target, 0);
    format!("ran to cycle {}", m.cpu.cycles)
}

/// Fetch + disassemble the instruction at `pc` (about to execute).
fn fetch_disasm(m: &mut Machine, pc: u32, thumb: bool) -> (u32, String) {
    if thumb {
        let hw = m.bus.read16(pc, pc, false) as u32;
        let hw2 = if (hw >> 11) == 0x1E {
            m.bus.read16(pc.wrapping_add(2), pc, false) as u32
        } else {
            0
        };
        (hw, thumb_disasm(pc, hw, hw2))
    } else {
        let w = m.bus.read32(pc, pc, false);
        (w, arm_disasm(pc, w))
    }
}

fn hit_bp(shared: &Arc<Mutex<DbgShared>>, pc: u32) -> bool {
    let sh = shared.lock().unwrap();
    sh.bp.contains(&pc)
}

fn hit_watch(_shared: &Arc<Mutex<DbgShared>>, _m: &Machine) -> bool {
    // Watchpoints on memory writes require a bus trace hook; deferred.
    false
}

fn toggle_watch(shared: &Arc<Mutex<DbgShared>>, addr: u32, mask: u32, enabled: bool) {
    let mut sh = shared.lock().unwrap();
    if let Some(w) = sh.watch.iter_mut().find(|w| w.addr == addr) {
        w.mask = mask;
        w.enabled = enabled;
    } else {
        sh.watch.push(WatchPoint { addr, mask, enabled });
    }
}

fn toggle_bp(shared: &Arc<Mutex<DbgShared>>, addr: u32, enabled: bool) {
    let mut sh = shared.lock().unwrap();
    if enabled {
        if !sh.bp.contains(&addr) {
            sh.bp.push(addr);
        }
    } else {
        sh.bp.retain(|a| *a != addr);
    }
}

fn set_running(shared: &Arc<Mutex<DbgShared>>, running: bool) {
    let mut sh = shared.lock().unwrap();
    sh.running = running;
}

fn set_stop_str(shared: &Arc<Mutex<DbgShared>>, stop: &str) {
    let mut sh = shared.lock().unwrap();
    sh.paused = true;
    sh.last_stop = Some(stop.to_string());
}
/// Refresh the shared CPU/PPU snapshot the HTTP thread serves from
/// (/state, /regs, /stack). Called by the worker after boot and after
/// every command that can move the machine.
fn refresh_snapshot(m: &mut Machine, snap: &crate::api::Snap, shared: &Arc<Mutex<DbgShared>>) {
    let pc = m.cpu.r[15].wrapping_sub(8);
    let thumb = m.cpu.thumb;
    let (raw, disasm) = fetch_disasm(m, pc, thumb);
    let s = Snapshot {
        r: m.cpu.r,
        cpsr: m.cpu.cpsr,
        cycles: m.cpu.cycles,
        thumb,
        halted: m.cpu.halted,
        pc,
        disasm,
        raw,
        ie: m.bus.read16(0x0400_0200, pc, false),
        iff: m.bus.read16(0x0400_0202, pc, false),
        ime: m.bus.read16(0x0400_0208, pc, false),
        dispstat: m.ppu.dispstat_flags(),
        vcount: m.ppu.line().max(0) as u16,
        frames: m.cpu.cycles / 280_896,
    };
    *snap.lock().unwrap() = Some(s);
    let _ = shared; // kept for symmetry with the other worker helpers
}

/// Read a memory window byte-by-byte from the bus. Bus reads go through
/// &mut Bus, so only the worker thread may do this.
fn read_mem_window(m: &mut Machine, addr: u32, len: u32) -> MemData {
    let mut data: Vec<u8> = Vec::with_capacity(len.min(1024) as usize);
    for i in 0..len.min(1024) {
        data.push(m.bus.read8(addr.wrapping_add(i), addr, false));
    }
    MemData { addr, data }
}
