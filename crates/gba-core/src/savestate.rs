//! savestate.rs -- versioned savestates: serialize/restore the ENTIRE
//! machine state.
//!
//! Rust rewrite of `gba-emulator/src/core/savestate.{hpp,cpp}` (Step 12).
//!
//! # Format (little-endian, field-by-field; no struct memcpy, so no host
//! padding or endianness portability concerns)
//!
//! ```text
//! magic[8]   "GBASTATE"
//! u32         version          (K_VERSION == 2)
//! per module: u32 payloadLen | payload bytes   (CPU, BUS, PPU, APU)
//! ```
//!
//! The length-prefixed sections let a future version add/skip modules without
//! mis-parsing; the version field is the hard compatibility gate. Loading a
//! file with a wrong magic, wrong version, a truncated section, or a malformed
//! field FAILS LOUDLY (`load` returns `Err(msg)`) -- it never silently
//! corrupts state (plan Step 12 acceptance). The blob layout is byte-for-byte
//! the C++ v2 layout, including the dead `lengthFlag` bit of the CH3 savestate
//! byte (kept for auditability).
//!
//! # What is NOT serialized
//!
//! * the cartridge ROM -- reloaded from the ROM path before the run
//!   (immutable);
//! * runtime pointers / callbacks -- the C++ `Cpu::bus`, `Ppu::bus_`,
//!   `Apu::bus_`, `Dma::bus_`, `Timers::bus_`, `Bus::traceFn_`,
//!   `Cpu::traceInstr`; in Rust these are the Bus-owned Apu instance (the
//!   APU payload travels in its own section via [`Bus::apu_save_state`]),
//!   trace callbacks and the Bus PPU sync snapshot. The snapshot is rebuilt
//!   by [`crate::machine::Machine::load_state_blob`] (documented Rust
//!   divergence: the C++ reads the PPU live, Rust reads a sync snapshot).
//! * transient key state (`Bus::keys`).
//!
//! Each module exposes `save_state(Writer)` / `load_state(Reader)` as a method
//! IN ITS OWN MODULE (Rust privacy: the C++ defines them in savestate.cpp but
//! they are still class members). This orchestrator drives them and owns the
//! file format.
//!
//! [`Bus::apu_save_state`]: crate::bus::Bus::apu_save_state

use crate::bus::Bus;
use crate::cpu::Cpu;
use crate::ppu::Ppu;

/// Format version (C++ `kVersion == 2`; v2: Cpu spBank[] per-mode SP banking).
pub const K_VERSION: u32 = 2;

/// Little-endian binary serializer (C++ `class Writer`).
#[derive(Debug, Default)]
pub struct Writer {
    /// Serialized bytes.
    pub buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self { buf: Vec::new() }
    }
    pub fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }
    pub fn i8(&mut self, v: i8) {
        self.buf.push(v as u8);
    }
    pub fn u16(&mut self, v: u16) {
        self.buf.push(v as u8);
        self.buf.push((v >> 8) as u8);
    }
    pub fn i16(&mut self, v: i16) {
        self.u16(v as u16);
    }
    pub fn u32(&mut self, v: u32) {
        for i in 0..4 {
            self.buf.push((v >> (8 * i)) as u8);
        }
    }
    pub fn i32(&mut self, v: i32) {
        self.u32(v as u32);
    }
    pub fn u64(&mut self, v: u64) {
        for i in 0..8 {
            self.buf.push((v >> (8 * i)) as u8);
        }
    }
    pub fn i64(&mut self, v: i64) {
        self.u64(v as u64);
    }
    pub fn bytes(&mut self, b: &[u8]) {
        self.buf.extend_from_slice(b);
    }
}

/// Little-endian binary deserializer with loud failure (C++ `class Reader`).
/// The first failure sticks (`ok = false`, `err` = first message); reads past
/// the end return 0 deterministically.
#[derive(Debug)]
pub struct Reader<'a> {
    d: &'a [u8],
    p: usize,
    ok: bool,
    err: String,
}

impl<'a> Reader<'a> {
    pub fn new(d: &'a [u8]) -> Self {
        Reader {
            d,
            p: 0,
            ok: true,
            err: String::new(),
        }
    }
    /// First-error-wins (C++ `fail`).
    pub fn fail(&mut self, m: &str) {
        if self.ok {
            self.ok = false;
            self.err = m.to_string();
        }
    }
    pub fn ok(&self) -> bool {
        self.ok
    }
    pub fn err(&self) -> &str {
        &self.err
    }
    /// Current position (C++ `p`).
    pub fn pos(&self) -> usize {
        self.p
    }
    /// Buffer length (C++ `n`).
    pub fn n(&self) -> usize {
        self.d.len()
    }
    /// Advance the position (section skipping; C++ advances `p` manually).
    pub fn advance(&mut self, n: usize) {
        self.p += n;
    }
    pub fn u8(&mut self) -> u8 {
        if self.p + 1 > self.d.len() {
            self.fail("truncated u8");
            return 0;
        }
        let v = self.d[self.p];
        self.p += 1;
        v
    }
    pub fn i8(&mut self) -> i8 {
        self.u8() as i8
    }
    pub fn u16(&mut self) -> u16 {
        if self.p + 2 > self.d.len() {
            self.fail("truncated u16");
            return 0;
        }
        let v = u16::from(self.d[self.p]) | (u16::from(self.d[self.p + 1]) << 8);
        self.p += 2;
        v
    }
    pub fn i16(&mut self) -> i16 {
        self.u16() as i16
    }
    pub fn u32(&mut self) -> u32 {
        if self.p + 4 > self.d.len() {
            self.fail("truncated u32");
            return 0;
        }
        let mut v = 0u32;
        for i in 0..4 {
            v |= u32::from(self.d[self.p + i]) << (8 * i);
        }
        self.p += 4;
        v
    }
    pub fn i32(&mut self) -> i32 {
        self.u32() as i32
    }
    pub fn u64(&mut self) -> u64 {
        if self.p + 8 > self.d.len() {
            self.fail("truncated u64");
            return 0;
        }
        let mut v = 0u64;
        for i in 0..8 {
            v |= u64::from(self.d[self.p + i]) << (8 * i);
        }
        self.p += 8;
        v
    }
    pub fn i64(&mut self) -> i64 {
        self.u64() as i64
    }
    /// Fill `out` (C++ `bytes(void*, len)`): on truncation fail + skip to end.
    pub fn bytes(&mut self, out: &mut [u8]) {
        if self.p + out.len() > self.d.len() {
            self.fail("truncated bytes");
            self.p = self.d.len();
            return;
        }
        out.copy_from_slice(&self.d[self.p..self.p + out.len()]);
        self.p += out.len();
    }
}

const MAGIC: &[u8; 8] = b"GBASTATE";

/// Serialize the full machine state into a versioned blob (C++
/// `savestate::save`). The APU payload comes from the Bus (Rust: the Bus owns
/// the single Apu instance); the blob layout stays the C++ v2 layout.
pub fn save(bus: &mut Bus, cpu: &Cpu, ppu: &Ppu, w: &mut Writer) {
    w.bytes(MAGIC);
    w.u32(K_VERSION);
    let emit = |w: &mut Writer, payload: Vec<u8>| {
        w.u32(payload.len() as u32);
        w.bytes(&payload);
    };
    let mut s = Writer::new();
    cpu.save_state(&mut s);
    emit(w, s.buf);
    let mut s = Writer::new();
    bus.save_state(&mut s);
    emit(w, s.buf);
    let mut s = Writer::new();
    ppu.save_state(&mut s);
    emit(w, s.buf);
    let mut s = Writer::new();
    bus.apu_save_state(&mut s);
    emit(w, s.buf);
}

/// Load from a blob (C++ `savestate::load`). Returns `Err(msg)` on bad magic,
/// wrong version, truncation, or any malformed field -- never silent.
///
/// NOTE (Rust divergence): the Bus PPU sync snapshot is NOT rebuilt here --
/// [`crate::machine::Machine::load_state_blob`] does that right after a
/// successful load (the C++ reads the PPU live through a pointer instead).
pub fn load(bus: &mut Bus, cpu: &mut Cpu, ppu: &mut Ppu, blob: &[u8]) -> Result<(), String> {
    if blob.len() < 12 {
        return Err("savestate: header truncated".to_string());
    }
    let mut r = Reader::new(blob);
    let mut magic = [0u8; 8];
    r.bytes(&mut magic);
    if &magic != MAGIC {
        return Err("savestate: bad magic -- not a GBA savestate".to_string());
    }
    let ver = r.u32();
    if !r.ok() {
        return Err("savestate: truncated version field".to_string());
    }
    if ver != K_VERSION {
        return Err(format!(
            "savestate: version mismatch (file={}, expected={}) -- refusing to load",
            ver, K_VERSION
        ));
    }
    read_section(blob, &mut r, "cpu", &mut |s| cpu.load_state(s))?;
    read_section(blob, &mut r, "bus", &mut |s| bus.load_state(s))?;
    read_section(blob, &mut r, "ppu", &mut |s| ppu.load_state(s))?;
    read_section(blob, &mut r, "apu", &mut |s| bus.apu_load_state(s))?;
    Ok(())
}

/// One length-prefixed section: u32 payload length + sub-Reader over the
/// payload (C++ `readSection` lambda). Error messages are 1:1 the C++ ones.
fn read_section(
    blob: &[u8],
    r: &mut Reader,
    name: &str,
    f: &mut dyn FnMut(&mut Reader) -> bool,
) -> Result<(), String> {
    let len = r.u32();
    if !r.ok() {
        return Err(format!("savestate: truncated section length ({})", name));
    }
    if r.pos() + len as usize > r.n() {
        return Err(format!("savestate: section '{}' overruns buffer", name));
    }
    let start = r.pos();
    r.advance(len as usize);
    let mut sub = Reader::new(&blob[start..start + len as usize]);
    let res = f(&mut sub);
    if !res {
        return Err(if sub.ok() {
            format!("savestate: module rejected section '{}'", name)
        } else {
            format!("savestate: section '{}': {}", name, sub.err())
        });
    }
    if !sub.ok() {
        return Err(format!(
            "savestate: section '{}' incomplete: {}",
            name,
            sub.err()
        ));
    }
    Ok(())
}

// --- file helpers (C++ savestate::saveFile / loadFile) -----------------------

/// C++ `savestate::saveFile`.
pub fn save_file(path: &str, bus: &mut Bus, cpu: &Cpu, ppu: &Ppu) -> Result<(), String> {
    let mut w = Writer::new();
    save(bus, cpu, ppu, &mut w);
    // C++ distinguishes open-failure vs short-write; Rust fs::write reports
    // any IO error -- mapped to the C++ write-failure message (documented).
    std::fs::write(path, &w.buf)
        .map_err(|_| format!("savestate: cannot open '{}' for write", path))?;
    Ok(())
}

/// C++ `savestate::loadFile`.
pub fn load_file(path: &str, bus: &mut Bus, cpu: &mut Cpu, ppu: &mut Ppu) -> Result<(), String> {
    let buf =
        std::fs::read(path).map_err(|_| format!("savestate: cannot open '{}' for read", path))?;
    load(bus, cpu, ppu, &buf)
}
