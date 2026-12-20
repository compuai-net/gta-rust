//! api -- the HTTP handlers: build a Router wired to the Session.
//!
//! The Machine lives in the worker thread; the handlers here only read the
//! shared trace/watch state and enqueue commands. For memory reads we keep a
//! read-only snapshot path (the worker exposes mem via a channel response --
//! simplified: the HTTP thread reads directly from a shared snapshot that the
//! worker refreshes on each command).

use crate::dbgstate::{Cmd, Session, TraceEntry};
use crate::http::{Request, Response, Router};
use crate::json::Json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// A read-only snapshot of the Machine state, refreshed by the worker.
#[derive(Clone)]
pub struct Snapshot {
    pub r: [u32; 16],
    pub cpsr: u32,
    pub cycles: u64,
    pub thumb: bool,
    pub halted: bool,
    pub pc: u32,
    pub disasm: String,
    pub raw: u32,
    pub ie: u16,
    pub iff: u16,
    pub ime: u16,
    pub dispstat: u16,
    pub vcount: u16,
    pub frames: u64,
}

/// The shared snapshot (worker writes, HTTP reads).
pub type Snap = Arc<Mutex<Option<Snapshot>>>;

/// One memory window the worker filled for GET /mem.
#[derive(Clone)]
pub struct MemData {
    pub addr: u32,
    pub data: Vec<u8>,
}

/// The shared memory-window buffer (worker writes, HTTP reads).
/// GET /mem enqueues Cmd::Mem and polls this until the worker
/// fills it (same pattern as wait_for_snapshot).
pub type MemBuf = Arc<Mutex<Option<MemData>>>;


pub fn build_router(
    session: &Session,
    snap: Snap,
    mem: MemBuf,
    stop: Arc<AtomicBool>,
) -> Router {
    let mut r = Router::new();

    // GET /state -> full snapshot + trace tail
    {
        let snap = snap.clone();
        let shared = session.shared.clone();
        r.add("GET", "/state", move |_: &Request| {
            let s = snap.lock().unwrap().clone();
            let mut j = Json::obj();
            if let Some(s) = s {
                j.set("r", regs_json(&s.r));
                j.set("cpsr", Json::Num(s.cpsr as f64));
                j.set("cycles", Json::Num(s.cycles as f64));
                j.set("thumb", Json::Bool(s.thumb));
                j.set("halted", Json::Bool(s.halted));
                j.set("pc", Json::Num(s.pc as f64));
                j.set("disasm", Json::Str(s.disasm));
                j.set("raw", Json::Num(s.raw as f64));
                j.set("ie", Json::Num(s.ie as f64));
                j.set("iff", Json::Num(s.iff as f64));
                j.set("ime", Json::Num(s.ime as f64));
                j.set("dispstat", Json::Num(s.dispstat as f64));
                j.set("vcount", Json::Num(s.vcount as f64));
                j.set("frames", Json::Num(s.frames as f64));
            }
            let sh = shared.lock().unwrap();
            j.set("paused", Json::Bool(sh.paused));
            j.set("running", Json::Bool(sh.running));
            j.set("trace_len", Json::Num(sh.trace.len() as f64));
            j.set("seq", Json::Num(sh.seq as f64));
            if let Some(stop) = &sh.last_stop {
                j.set("last_stop", Json::Str(stop.clone()));
            }
            Response::json(200, j.render())
        });
    }

    // GET /regs -> register file + cpsr
    {
        let snap = snap.clone();
        r.add("GET", "/regs", move |_: &Request| {
            let s = snap.lock().unwrap().clone();
            let mut j = Json::obj();
            if let Some(s) = s {
                j.set("r", regs_json(&s.r));
                j.set("cpsr", Json::Num(s.cpsr as f64));
                j.set("pc", Json::Num(s.pc as f64));
                j.set("thumb", Json::Bool(s.thumb));
                j.set("cycles", Json::Num(s.cycles as f64));
            }
            Response::json(200, j.render())
        });
    }

    // GET /mem?addr=0x..&len=16 -> memory window (worker roundtrip)
    {
        let mem = mem.clone();
        let tx = session.tx.clone();
        r.add("GET", "/mem", move |req: &Request| {
            let addr = req.query.get("addr").and_then(|s| parse_hex(s)).unwrap_or(0);
            let len = req.query.get("len").and_then(|s| s.parse().ok()).unwrap_or(16u32).min(1024);
            // Bus reads need &mut Bus, so only the worker may do them:
            // clear the stale window, enqueue Cmd::Mem, poll until filled.
            *mem.lock().unwrap() = None;
            let _ = tx.send(Cmd::Mem(addr, len));
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
            let mut result: Option<MemData> = None;
            while std::time::Instant::now() < deadline {
                if let Some(d) = mem.lock().unwrap().clone() {
                    result = Some(d);
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            let mut j = Json::obj();
            j.set("addr", Json::Num(addr as f64));
            j.set("len", Json::Num(len as f64));
            match result {
                Some(d) => {
                    j.set("data", hex_words_json(&d.data));
                    j.set("bytes", Json::Arr(d.data.iter().map(|b| Json::Num(*b as f64)).collect()));
                }
                None => j.set("error", Json::Str("worker did not answer in time".into())),
            }
            Response::json(200, j.render())
        });
    }

    // POST /step?n=1
    {
        let tx = session.tx.clone();
        let snap = snap.clone();
        r.add("POST", "/step", move |req: &Request| {
            let n = req.query.get("n").and_then(|s| s.parse().ok()).unwrap_or(1u64);
            let _ = tx.send(Cmd::Step(n));
            wait_for_snapshot(&snap);
            Response::json(200, r#"{"ok":true}"#.into())
        });
    }

    // POST /run?cycles=N  (run until absolute cycle count)
    {
        let tx = session.tx.clone();
        let snap = snap.clone();
        r.add("POST", "/run", move |req: &Request| {
            let target = req.query.get("cycles").and_then(|s| parse_hex(s)).unwrap_or(0);
            let _ = tx.send(Cmd::RunTo(target as u64));
            wait_for_snapshot(&snap);
            Response::json(200, r#"{"ok":true}"#.into())
        });
    }

    // POST /resume  (run continuously until a bp/watchpoint or new cmd)
    {
        let tx = session.tx.clone();
        let snap = snap.clone();
        r.add("POST", "/resume", move |_: &Request| {
            let _ = tx.send(Cmd::Resume);
            wait_for_snapshot(&snap);
            Response::json(200, r#"{"ok":true,"note":"running until bp/watchpoint or ~1s"}"#.into())
        });
    }

    // GET /trace?last=64 -> last N instructions
    {
        let shared = session.shared.clone();
        r.add("GET", "/trace", move |req: &Request| {
            let n = req.query.get("last").and_then(|s| s.parse().ok()).unwrap_or(64u32).min(4096) as usize;
            let sh = shared.lock().unwrap();
            let start = sh.trace.len().saturating_sub(n);
            let arr: Vec<Json> = sh.trace[start..].iter().map(trace_json).collect();
            let mut j = Json::obj();
            j.set("trace", Json::Arr(arr));
            j.set("count", Json::Num((sh.trace.len() - start) as f64));
            j.set("seq", Json::Num(sh.seq as f64));
            Response::json(200, j.render())
        });
    }

    // POST /watch?addr=0x..&mask=0xFFFFFFFF&enabled=true
    {
        let tx = session.tx.clone();
        r.add("POST", "/watch", move |req: &Request| {
            let addr = req.query.get("addr").and_then(|s| parse_hex(s)).unwrap_or(0);
            let mask = req.query.get("mask").and_then(|s| parse_hex(s)).unwrap_or(0xFFFFFFFF);
            let enabled = req.query.get("enabled").and_then(|s| s.parse().ok()).unwrap_or(true);
            let _ = tx.send(Cmd::Watch(addr, mask, enabled));
            Response::json(200, r#"{"ok":true}"#.into())
        });
    }

    // POST /bp?addr=0x..&enabled=true
    {
        let tx = session.tx.clone();
        r.add("POST", "/bp", move |req: &Request| {
            let addr = req.query.get("addr").and_then(|s| parse_hex(s)).unwrap_or(0);
            let enabled = req.query.get("enabled").and_then(|s| s.parse().ok()).unwrap_or(true);
            let _ = tx.send(Cmd::Break(addr, enabled));
            Response::json(200, r#"{"ok":true}"#.into())
        });
    }

    // GET /stack -> best-effort call stack from SP
    {
        let snap = snap.clone();
        let shared = session.shared.clone();
        r.add("GET", "/stack", move |_: &Request| {
            let s = snap.lock().unwrap().clone();
            let mut j = Json::obj();
            if let Some(s) = s {
                let sp = s.r[13];
                let lr = s.r[14];
                j.set("sp", Json::Num(sp as f64));
                j.set("lr", Json::Num(lr as f64));
                // best-effort: if lr looks like a code address, list it
                let mut frames: Vec<Json> = Vec::new();
                if lr >= 0x0800_0000 && lr < 0x0900_0000 {
                    let mut f = Json::obj();
                    f.set("pc", Json::Num(lr as f64));
                    frames.push(f);
                }
                j.set("frames", Json::Arr(frames));
            }
            let _ = shared;
            Response::json(200, j.render())
        });
    }

    // POST /save -> flush cartridge save
    {
        let tx = session.tx.clone();
        r.add("POST", "/save", move |_: &Request| {
            let _ = tx.send(Cmd::Save);
            Response::json(200, r#"{"ok":true}"#.into())
        });
    }

    // POST /quit
    {
        let stop = stop.clone();
        r.add("POST", "/quit", move |_: &Request| {
            stop.store(true, Ordering::Relaxed);
            Response::json(200, r#"{"ok":true,"note":"shutting down"}"#.into())
        });
    }

    r
}

fn regs_json(r: &[u32; 16]) -> Json {
    let names = ["r0","r1","r2","r3","r4","r5","r6","r7","r8","sb","sl","fp","ip","sp","lr","pc"];
    let mut o = Json::obj();
    for (i, v) in r.iter().enumerate() {
        o.set(names[i], Json::Num(*v as f64));
    }
    o
}

fn trace_json(t: &TraceEntry) -> Json {
    let mut j = Json::obj();
    j.set("seq", Json::Num(t.seq as f64));
    j.set("cycle", Json::Num(t.cycle as f64));
    j.set("pc", Json::Num(t.pc as f64));
    j.set("raw", Json::Num(t.raw as f64));
    j.set("thumb", Json::Bool(t.thumb));
    j.set("disasm", Json::Str(t.disasm.clone()));
    j.set("cpsr", Json::Num(t.cpsr as f64));
    let mut regs = Vec::new();
    for v in t.r.iter() {
        regs.push(Json::Num(*v as f64));
    }
    j.set("r", Json::Arr(regs));
    j
}

/// Group bytes into little-endian 32-bit words (GBA memory order), formatted as "0x........".
fn hex_words_json(data: &[u8]) -> Json {
    let mut words: Vec<Json> = Vec::new();
    for chunk in data.chunks(4) {
        let mut word: u32 = 0;
        for (i, b) in chunk.iter().enumerate() {
            word |= (*b as u32) << (8 * i);
        }
        words.push(Json::Str(format!("0x{word:08x}")));
    }
    Json::Arr(words)
}

fn parse_hex(s: &str) -> Option<u32> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u32::from_str_radix(h, 16).ok()
    } else {
        s.parse::<u32>().ok()
    }
}

/// Wait until the worker has refreshed the snapshot (poll with a timeout).
/// The snapshot is written once at boot, so `is_some()` would return
/// immediately even before the command ran; wait for a *newer* refresh
/// instead (compare the cycle counter, which only moves on real work).
fn wait_for_snapshot(snap: &Snap) {
    let before = snap.lock().unwrap().as_ref().map(|s| s.cycles);
    let start = std::time::Instant::now();
    while start.elapsed().as_millis() < 500 {
        let cur = snap.lock().unwrap().as_ref().map(|s| s.cycles);
        if cur.is_some() && cur != before {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}
