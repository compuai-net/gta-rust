//! trace.rs -- trace plumbing (Rust rewrite of gba-emulator/src/core/
//! trace.hpp, Step 02 "gboy-lesson infrastructure").
//!
//! Two record kinds:
//!   MEM/MMIO  - every Bus access (addr, size, val, pc, R/W). Works even
//!               without a CPU, because the scripted EWRAM self-test in the
//!               driver drives the Bus.
//!   I          - instruction trace (PC, thumb, CPSR, full r0..r15 dump).
//!
//! # Formatting quirks reproduced 1:1 (the goldens are byte contracts)
//!
//! * Addresses/values print as lowercase hex WITHOUT zero padding (C++
//!   `std::hex`); the `size=` field prints decimal.
//! * Instruction-trace register names: for i < 10 the C++ prints "0" then
//!   `i` (still under `std::hex`, but 0-9 are identical in hex) -> "r00"..
//!   "r09"; for i >= 10 the empty prefix then `i` in HEX -> "ra".."rf"
//!   (NOT "r10".."r15"! That is what the golden files contain).
//! * The instruction callback in the C++ driver (gba.cpp `instrTraceCb`)
//!   hardcodes `thumb = false`, so I-lines always print `thumb=0` even for
//!   Thumb code. The formatter takes the flag; the DRIVER must pass false
//!   to stay byte-identical (see the trace-contract tests).

use std::fs::File;
use std::io::Write;

/// Header metadata (C++ `TraceInfo`).
#[derive(Debug, Clone)]
pub struct TraceInfo {
    /// Basename of the ROM, for the header line.
    pub rom_name: String,
    pub frames: u32,
}

/// MEM vs MMIO classification (C++ gba.cpp: `(a >= 0x04000000 && a <
/// 0x04000400) ? "MMIO" : "MEM"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemKind {
    Mem,
    Mmio,
}

impl MemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MemKind::Mem => "MEM",
            MemKind::Mmio => "MMIO",
        }
    }
}

pub fn classify_mem(addr: u32) -> MemKind {
    if (0x0400_0000..0x0400_0400).contains(&addr) {
        MemKind::Mmio
    } else {
        MemKind::Mem
    }
}

/// `# gba-trace v1 rom=<name> frames=<n>` (decimal).
pub fn fmt_header(info: &TraceInfo) -> String {
    format!(
        "# gba-trace v1 rom={} frames={}\n",
        info.rom_name, info.frames
    )
}

/// `{MEM|MMIO} {W|R} addr=0x.. size=N val=0x.. pc=0x..` -- hex unpadded,
/// size decimal (C++ `TraceSink::mem`).
pub fn fmt_mem(kind: MemKind, is_write: bool, addr: u32, size: u8, val: u32, pc: u32) -> String {
    format!(
        "{} {} addr=0x{:x} size={} val=0x{:x} pc=0x{:x}\n",
        kind.as_str(),
        if is_write { "W" } else { "R" },
        addr,
        size,
        val,
        pc
    )
}

/// `I pc=0x.. thumb=N cpsr=0x.. r00=0x.. ... rf=0x..` (C++ `TraceSink::
/// instr`, including the r10..r15 -> ra..rf hex quirk).
pub fn fmt_instr(pc: u32, thumb: bool, cpsr: u32, r: &[u32; 16]) -> String {
    let mut s = format!(
        "I pc=0x{:x} thumb={} cpsr=0x{:x}",
        pc,
        if thumb { 1 } else { 0 },
        cpsr
    );
    for (i, &reg) in r.iter().enumerate() {
        // C++: `<< " r" << (i < 10 ? "0" : "") << i` with std::hex active.
        let name = if i < 10 {
            format!("0{:x}", i)
        } else {
            format!("{:x}", i)
        };
        s.push_str(&format!(" r{}=0x{:x}", name, reg));
    }
    s.push('\n');
    s
}

/// Buffered trace file writer (C++ `TraceSink`).
#[derive(Debug)]
pub struct TraceSink {
    file: Option<File>,
}

impl TraceSink {
    /// Open `path` (truncate) and write the header line. C++ returns false
    /// when the file could not be opened.
    pub fn open(path: &str, info: &TraceInfo) -> std::io::Result<Self> {
        let mut file = File::create(path)?;
        file.write_all(fmt_header(info).as_bytes())?;
        Ok(TraceSink { file: Some(file) })
    }

    fn write_line(&mut self, line: &str) {
        if let Some(f) = self.file.as_mut() {
            let _ = f.write_all(line.as_bytes());
        }
    }

    pub fn mem(&mut self, kind: MemKind, is_write: bool, addr: u32, size: u8, val: u32, pc: u32) {
        self.write_line(&fmt_mem(kind, is_write, addr, size, val, pc));
    }

    pub fn instr(&mut self, pc: u32, thumb: bool, cpsr: u32, r: &[u32; 16]) {
        self.write_line(&fmt_instr(pc, thumb, cpsr, r));
    }

    pub fn close(&mut self) {
        self.file = None; // File drop flushes
    }

    pub fn ok(&self) -> bool {
        self.file.is_some()
    }
}
