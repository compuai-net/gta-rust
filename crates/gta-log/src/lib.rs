//! gta-log: level-based logging for the gta-rust GBA emulator (debugging aid).
//!
//! Levels (numeric value decides filtering, higher = more verbose):
//!   Off(0) < Error(1) < Warn(2) < Info(3) < Debug(4) < Trace(5)
//!
//! Configuration via environment (read once with `init_from_env`, or set the
//! individual knobs programmatically):
//!   GTA_LOG=trace|debug|info|warn|error|off   (default: info)
//!   GTA_LOG_MODULE=apu                        (substring filter on module path)
//!   GTA_LOG_FILE=/tmp/gta.log                 (append to file; default stderr)
//!
//! Macros: `gerror!` / `gwarn!` / `ginfo!` / `gdebug!` / `gtrace!`.
//! The message is only formatted when level+module filter pass, so disabled
//! logs cost a single relaxed atomic load (safe on emulator hot paths).
//! Optionally every line is prefixed with the emulator cycle counter via
//! `set_cycle_source` -- wire it to the CPU cycle count once cpu.rs lands.
//!
//! Example output:
//!   [INFO] apu: master enabled
//!   [DEBUG c=168736375] apu: fifo replay request: timer 0

use std::fmt::{self, Write as _};
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Log level. The numeric value decides filtering (higher = more verbose).
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    Off = 0,
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
    Trace = 5,
}

impl Level {
    pub const fn num(self) -> usize {
        self as usize
    }

    /// Parse a level name (case-insensitive). "0".."5" also accepted.
    pub fn parse(s: &str) -> Option<Level> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "off" | "0" => Level::Off,
            "error" | "1" => Level::Error,
            "warn" | "warning" | "2" => Level::Warn,
            "info" | "3" => Level::Info,
            "debug" | "4" => Level::Debug,
            "trace" | "5" => Level::Trace,
            _ => return None,
        })
    }

    const fn from_num(n: usize) -> Level {
        match n {
            1 => Level::Error,
            2 => Level::Warn,
            3 => Level::Info,
            4 => Level::Debug,
            5 => Level::Trace,
            _ => Level::Off,
        }
    }

    const fn tag(self) -> &'static str {
        match self {
            Level::Off => "OFF",
            Level::Error => "ERROR",
            Level::Warn => "WARN",
            Level::Info => "INFO",
            Level::Debug => "DEBUG",
            Level::Trace => "TRACE",
        }
    }
}

/// Output destination. `log_line` receives one already-formatted line
/// (including the trailing newline); interior mutability keeps sinks shareable
/// through an `Arc` without `&mut` plumbing.
pub trait LogSink: Send + Sync {
    fn log_line(&self, line: &str);
}

struct StderrSink;

impl LogSink for StderrSink {
    fn log_line(&self, line: &str) {
        use std::io::Write;
        let mut err = io::stderr();
        let _ = err.write_all(line.as_bytes());
    }
}

struct FileSink(Mutex<io::BufWriter<std::fs::File>>);

impl LogSink for FileSink {
    fn log_line(&self, line: &str) {
        use std::io::Write;
        let mut w = self.0.lock().unwrap();
        let _ = w.write_all(line.as_bytes());
        let _ = w.flush();
    }
}

static LEVEL: AtomicUsize = AtomicUsize::new(Level::Info.num());
static MODULE_FILTER: Mutex<Option<String>> = Mutex::new(None);
static SINK: Mutex<Option<Arc<dyn LogSink>>> = Mutex::new(None);
static CYCLE_SRC: Mutex<Option<fn() -> u64>> = Mutex::new(None);

/// True when a message of `level` from `module` would be emitted.
pub fn enabled(level: Level, module: &str) -> bool {
    let max = LEVEL.load(Ordering::Relaxed);
    if max == Level::Off.num() || level.num() > max {
        return false;
    }
    match MODULE_FILTER.lock().unwrap().as_deref() {
        Some(f) => module.contains(f),
        None => true,
    }
}

/// Format and write one log line. Called by the macros after `enabled()`.
pub fn emit(level: Level, module: &str, args: fmt::Arguments) {
    let mut line = String::new();
    let cyc = CYCLE_SRC.lock().unwrap().map(|f| f());
    match cyc {
        Some(c) => {
            let _ = write!(line, "[{} c={}] {}: ", level.tag(), c, short_module(module));
        }
        None => {
            let _ = write!(line, "[{}] {}: ", level.tag(), short_module(module));
        }
    }
    let _ = writeln!(line, "{}", args);
    write_line(&line);
}

/// Strip the crate prefix so lines stay compact (`gba_core::apu` -> `apu`).
pub fn short_module(module: &str) -> &str {
    module.strip_prefix("gba_core::").unwrap_or(module)
}

fn write_line(line: &str) {
    let guard = SINK.lock().unwrap();
    match guard.as_ref() {
        Some(w) => w.log_line(line),
        None => StderrSink.log_line(line),
    }
}

/// Set the maximum level (messages above it are suppressed).
pub fn set_level(l: Level) {
    LEVEL.store(l.num(), Ordering::Relaxed);
}

pub fn get_level() -> Level {
    Level::from_num(LEVEL.load(Ordering::Relaxed))
}

/// Restrict logging to modules whose path contains `filter` (None = all).
pub fn set_module_filter(filter: Option<&str>) {
    *MODULE_FILTER.lock().unwrap() = filter.map(|s| s.to_string());
}

/// Redirect log output (None = stderr, the default).
pub fn set_output(w: Arc<dyn LogSink>) {
    *SINK.lock().unwrap() = Some(w);
}

/// Back to stderr.
pub fn clear_output() {
    *SINK.lock().unwrap() = None;
}

/// Prefix every line with the emulator cycle counter, e.g. `[INFO c=42]`.
/// Pass None to remove the prefix again.
pub fn set_cycle_source(f: Option<fn() -> u64>) {
    *CYCLE_SRC.lock().unwrap() = f;
}

/// Read GTA_LOG / GTA_LOG_MODULE / GTA_LOG_FILE and apply them.
/// Returns the effective level.
pub fn init_from_env() -> Level {
    if let Ok(v) = std::env::var("GTA_LOG") {
        if let Some(l) = Level::parse(&v) {
            set_level(l);
        }
    }
    if let Ok(v) = std::env::var("GTA_LOG_MODULE") {
        if !v.trim().is_empty() {
            set_module_filter(Some(v.trim()));
        }
    }
    if let Ok(p) = std::env::var("GTA_LOG_FILE") {
        if !p.trim().is_empty() {
            match std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(p.trim())
            {
                Ok(f) => set_output(Arc::new(FileSink(Mutex::new(io::BufWriter::new(f))))),
                Err(e) => eprintln!("gta-log: cannot open GTA_LOG_FILE {p}: {e}"),
            }
        }
    }
    get_level()
}

/// Restore defaults (used by tests; production code should not need this).
pub fn reset() {
    set_level(Level::Info);
    set_module_filter(None);
    set_cycle_source(None);
    clear_output();
}

/// In-memory sink for tests: collects everything that is emitted.
pub struct Capture {
    buf: Mutex<Vec<u8>>,
}

impl LogSink for Capture {
    fn log_line(&self, line: &str) {
        self.buf.lock().unwrap().extend_from_slice(line.as_bytes());
    }
}

impl Capture {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.buf.lock().unwrap()).into_owned()
    }
}

/// Install a `Capture` sink and hand back a handle to inspect the output.
pub fn install_capture() -> Arc<Capture> {
    let c = Arc::new(Capture {
        buf: Mutex::new(Vec::new()),
    });
    set_output(Arc::clone(&c) as Arc<dyn LogSink>);
    c
}

#[macro_export]
macro_rules! glog {
    ($level:ident, $($arg:tt)+) => {{
        if $crate::enabled($crate::Level::$level, module_path!()) {
            $crate::emit($crate::Level::$level, module_path!(), format_args!($($arg)+));
        }
    }};
}

#[macro_export]
macro_rules! gerror {
    ($($arg:tt)+) => { $crate::glog!(Error, $($arg)+) };
}
#[macro_export]
macro_rules! gwarn {
    ($($arg:tt)+) => { $crate::glog!(Warn, $($arg)+) };
}
#[macro_export]
macro_rules! ginfo {
    ($($arg:tt)+) => { $crate::glog!(Info, $($arg)+) };
}
#[macro_export]
macro_rules! gdebug {
    ($($arg:tt)+) => { $crate::glog!(Debug, $($arg)+) };
}
#[macro_export]
macro_rules! gtrace {
    ($($arg:tt)+) => { $crate::glog!(Trace, $($arg)+) };
}
