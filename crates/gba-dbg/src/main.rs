//! gba-dbg -- live GBA step-debugger as a local HTTP server.
//!
//! Usage: gba-dbg --rom <rom> [--bios <bios>] [--port 7777] [--save <sav>]
//!
//! The emulator runs in a worker thread; the HTTP thread serves a tiny REST
//! API for stepping, memory inspection, watchpoints, breakpoints, trace ring,
//! call stack, and save flush. All gba-core mutation stays single-threaded.

mod api;
mod dbgstate;
mod http;
mod json;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut rom = String::new();
    let mut bios = String::new();
    let mut port: u16 = 7777;
    let mut save = String::new();

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--rom" if i + 1 < args.len() => {
                rom = args[i + 1].clone();
                i += 2;
            }
            "--bios" if i + 1 < args.len() => {
                bios = args[i + 1].clone();
                i += 2;
            }
            "--port" if i + 1 < args.len() => {
                port = args[i + 1].parse().unwrap_or(7777);
                i += 2;
            }
            "--save" if i + 1 < args.len() => {
                save = args[i + 1].clone();
                i += 2;
            }
            s => {
                eprintln!("gba-dbg: unknown arg '{}'", s);
                std::process::exit(2);
            }
        }
    }

    if rom.is_empty() {
        eprintln!("usage: gba-dbg --rom <rom> [--bios <bios>] [--port 7777] [--save <sav>]");
        std::process::exit(2);
    }

    // Boot the session (worker thread + Machine).
    let session = dbgstate::Session::spawn(&rom, &bios, &save);
    eprintln!("gba-dbg: session spawned for {}", rom);

    // Shared snapshot (worker writes, HTTP reads). For simplicity we keep a
    // raw Option; the worker refreshes it on each command via a channel.
    // The worker owns the snapshot/mem handles and refreshes them after
    // boot and after every command (see dbgstate::Session); the HTTP
    // thread reads the same handles via the session.
    let stop = Arc::new(AtomicBool::new(false));

    // Build the router.
    let router = api::build_router(&session, session.snap.clone(), session.mem.clone(), stop.clone());

    // Spawn the HTTP server in a thread; the main thread waits for /quit.
    let http_stop = stop.clone();
    std::thread::spawn(move || {
        http::serve(router, port, &http_stop);
    });

    // Wait until the stop flag is set (by /quit) or the user Ctrl+C's.
    eprintln!("gba-dbg: debugger ready on http://127.0.0.1:{}", port);
    eprintln!("gba-dbg: press Ctrl+C or POST /quit to stop");
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    // Tell the worker to shut down.
    session.send(dbgstate::Cmd::Quit);
    eprintln!("gba-dbg: shutting down");
}