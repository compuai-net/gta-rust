//! machine.rs -- the interactive machine (Rust rewrite of
//! gba-emulator/src/core/machine.{hpp,cpp}, Step 14).
//!
//! One owner of Bus/PPU/APU/CPU/audio ring with the BIOS-less boot sequence
//! and the golden-verified cycle loop extracted verbatim from gba_run
//! (Steps 06-13). The CLI and the public front-end API both drive a
//! Machine. THE LOOP BODY MUST STAY BYTE-IDENTICAL to the C++ reference or
//! the goldens break (they were recorded against exactly this sequence).
//!
//! # Structural divergence from C++ (documented, observationally neutral)
//!
//! * C++ `Machine` owns `Apu apu` and the Bus holds a POINTER to it; the
//!   Rust Bus OWNS the attached Apu copy (Phase 3.2 `attach_apu` by value).
//!   The Machine therefore pumps audio through `bus.apu_mut()` -- same
//!   single instance the Bus routes sound MMIO writes to, so semantics
//!   match. A refactor to pointer-like sharing is unnecessary.
//! * C++ wires `ppu(&bus)`/`cpu.bus = &bus` via pointers; the Rust CPU
//!   takes the bus as a `MemBus` argument to `step()`, and the PPU takes it
//!   as an explicit `&mut Bus` argument to `step()` (Phase 4). The Bus keeps
//!   a DISPSTAT/VCOUNT sync snapshot refreshed at the end of every PPU step
//!   (ppu.rs module docs) instead of the C++ live pointer read.
//! * `.sav` handling (C++ `Machine::boot` force/loadFile + gba_run
//!   auto-save) is ported (Phase 5): boot() applies the force option and
//!   loads an existing .sav (authoritative); [`Machine::flush_sav`] is the
//!   explicit auto-save seam (C++ gba_run does it on clean exit).

use crate::apu::Apu;
use crate::audio::AudioRing;
use crate::bus::Bus;
use crate::cart::Cartridge;
use crate::cpu::Cpu;
use crate::ppu::{self, Ppu};

/// Optional .sav overrides for boot() (empty = CLI defaults; C++ `SavOpts`).
#[derive(Debug, Clone, Default)]
pub struct SavOpts {
    /// "" -> romPath + ".sav".
    pub path: String,
    /// "" / "auto" -> sniff; else sram/flash/eeprom4k/eeprom8k/none
    /// (C++ `SavOpts::forceType`, wired in boot() since Phase 5).
    pub force_type: String,
    pub force_size: u32,
}

/// The emulator machine (C++ `class Machine`).
pub struct Machine {
    pub bus: Bus,
    pub ppu: Ppu,
    pub cpu: Cpu,
    pub ring: AudioRing,
    pub cart: Cartridge,
    pub rom_path: String,
    /// Resolved .sav path used by boot().
    pub sav_path: String,
    pub sav_loaded: bool,
    /// Windows-boot-crash hardening (Option a, 2026-12-12): boot() failing
    /// must never leave a zeroed CPU that runToCycle()/runFrame() would
    /// happily step (fetch at r[15]-8 = 0xfffffff8 -- the exact parked
    /// Windows signature). The guard turns that silent failure into a loud
    /// refusal.
    pub booted: bool,
    /// When true (driver --wav-full), the audio pump's backlog cap is
    /// lifted: the driver drains the ring per frame and accumulates the
    /// whole run, so the 2 s cap must not stall production. The GUI
    /// never sets this (its SDL audio callback consumes the ring).
    pub capture_full: bool,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

/// Framebuffer geometry words (C++ `Machine::kFbW/kFbH`).
pub const K_FB_W: usize = ppu::FB_W;
pub const K_FB_H: usize = ppu::FB_H;

impl Machine {
    pub fn new() -> Self {
        let mut bus = Bus::new();
        // C++: bus.attachApu(&apu) -- pointer sharing; Rust: the Bus owns
        // the single Apu instance (see module docs).
        bus.attach_apu(Apu::new());
        Machine {
            bus,
            ppu: Ppu::new(),
            cpu: Cpu::new(),
            ring: AudioRing::new(AudioRing::SAMPLE_RATE * 2),
            cart: Cartridge::default(),
            rom_path: String::new(),
            sav_path: String::new(),
            sav_loaded: false,
            booted: false,
            capture_full: false,
        }
    }

    /// bus.loadRom + cart.parse + .sav resolution + BIOS-less reset -- the
    /// exact sequence gba_run used before Step 14. false = ROM could not be
    /// loaded (C++ `Machine::boot`).
    /// Load a real GBA BIOS image from disk (emibios / gba_bios.bin). Must be
    /// called before boot(); boot() then enters at the BIOS reset vector.
    pub fn load_bios(&mut self, path: &str) -> bool {
        match std::fs::read(path) {
            Ok(data) => self.bus.load_bios(&data),
            Err(_) => false,
        }
    }

    pub fn boot(&mut self, rom_path: &str, sav: &SavOpts) -> bool {
        self.rom_path = rom_path.to_string();
        if !self.bus.load_rom(rom_path) {
            return false;
        }
        self.cart.parse(self.bus.rom());

        // Step 11: cartridge backup (.sav). Media selection order (C++
        // machine.cpp): existing .sav (authoritative) > --save force > lazy
        // sniff on the first cart write (inside CartSave::sniff).
        self.sav_path = if sav.path.is_empty() {
            format!("{}.sav", rom_path)
        } else {
            sav.path.clone()
        };
        let force_valid = !sav.force_type.is_empty() && sav.force_type != "auto";
        if force_valid {
            let m = crate::cart_save::CartMedia::parse(&sav.force_type);
            self.bus.cart_save_mut().force_media(m, sav.force_size);
        }
        self.sav_loaded = self.bus.cart_save_mut().load_file(&self.sav_path);

        // Step 06: real boot, BIOS-less hand-off (exact former gba_run
        // sequence): regs 0, SVC... (see C++ comment); GBATEK SP_svc
        // 0x03007FE0; PC = cart entry branch; IME off; CPSR.I unmasked --
        // commercial carts never clear CPSR.I themselves and rely on VBlank
        // IRQs from the first frame (verified against SpongeBob).
        if self.bus.has_bios() {
            // Real-BIOS boot (--bios): enter at the BIOS reset vector
            // 0x00000000. Core convention r[15] == fetch_addr + 8, and
            // reset(0) sets r[15] = 0x00000008, so the first fetch lands on
            // 0x00000000. The BIOS performs WRAM init / header check / IRQ
            // setup and hands off to the cart at 0x08000000.
            self.cpu.reset(0x0000_0000);
            self.cpu.ime = false;
            self.booted = true;
            return true;
        }
        self.cpu.reset(0x0800_0000);
        self.cpu.r[13] = 0x0300_7FE0;
        // KNOWN LATENT BUG (documented 2026-12-12, root-cause session
        // Option a, reproduced FAITHFULLY here -- the golden traces were
        // recorded WITH it): the core convention is r[15] == fetch_addr + 8
        // (stepArm fetches at r[15]-8), and reset() already set r[15] =
        // romBase + 8 = 0x08000008, so the FIRST fetch should land on the
        // cart entry branch at 0x08000000. This overwrite to 0x08000000
        // instead makes the first two fetches hit unmapped 0x07fffff8/
        // 0x07fffffc; OPEN_BUS=0 -> andeq NOPs, harmless on every platform
        // (deterministic), but wrong and fragile. REMOVING the overwrite
        // was tested 2026-12-12 on the C++ side: all golden PNGs stay
        // byte-identical, but scroll/affine trace logs and the fifo_stress
        // WAV pick up a 2-cycle phase shift -> deferred (needs golden
        // re-record + user sign-off). The Rust port keeps the bug so the
        // Instr/Cycle goldens match byte-exactly.
        self.cpu.r[15] = 0x0800_0000;
        self.cpu.ime = false;
        self.cpu.cpsr &= !0x80;
        self.booted = true;
        true
    }

    /// Run until cpu.cycles >= target. Heartbeat diagnostics (the former
    /// gba_run GBA_HEARTBEAT block, same format) when hb_every > 0.
    /// C++ `Machine::runToCycle`.
    pub fn run_to_cycle(&mut self, target: u64, hb_every: u64) {
        if !self.booted {
            // Never step a CPU that was never reset: r[] would be zero and
            // the first fetch would land at 0xfffffff8 (the Windows
            // parked-CPU signature). Loud refusal instead.
            eprintln!(
                "Machine::run_to_cycle: boot() has not succeeded -- refusing to step an un-reset CPU"
            );
            return;
        }
        let mut last_hb: u64 = 0;
        while self.cpu.cycles < target {
            let c = self.cpu.step(&mut self.bus);
            if c == 0 {
                break; // defensive: never spin forever
            }
            if hb_every != 0 && self.cpu.cycles - last_hb >= hb_every {
                last_hb = self.cpu.cycles;
                let pc = self.cpu.r[15].wrapping_sub(8); // r[15] == fetch_addr + 8
                let in_stub = (0x0300_0000..0x0300_0400).contains(&pc);
                let ie = self.bus.read16(0x0400_0200, 0, false);
                let iff = self.bus.read16(0x0400_0202, 0, false);
                let im = self.bus.read16(0x0400_0208, 0, false);
                eprintln!(
                    "{}",
                    heartbeat_line(
                        self.cpu.cycles,
                        pc,
                        in_stub,
                        &self.cpu.r,
                        self.cpu.cpsr & 0xFF,
                        ie,
                        iff,
                        im
                    )
                );
            }
            // C++ `ppu.step(c)` -- the Ppu holds a Bus* backref; Rust passes
            // the bus explicitly (disjoint-field borrow: ppu + bus).
            self.ppu.step(&mut self.bus, c);
            self.bus.step_timers(c); // Step 06: timers run on the master clock
                                     // Audio: ~cycles/350 samples (~802/frame at 48 kHz /
                                     // ~59.73 Hz), compared against the ABSOLUTE produced
                                     // counter (pending() is only a relative backlog, so
                                     // comparing the two directly stalled the pump once the
                                     // ring filled). The backlog cap (2 s = 96000) keeps an
                                     // un-consumed run (headless --audio off, no consumer)
                                     // from growing without bound: production pauses while
                                     // the ring is full and resumes as soon as a consumer
                                     // drains -- each iteration adds exactly one sample, so
                                     // this can never spin forever (the Step 10 frame-120
                                     // stall fix, kept).
            let audio_target = self.cpu.cycles / 350;
            // Full-capture mode: lift the 2 s backlog cap (the driver
            // drains per frame, so the ring stays shallow). The legacy cap
            // still bounds the --audio-off / GUI path.
            let audio_cap = if self.capture_full {
                u64::MAX
            } else {
                self.ring.capacity() as u64
            };
            while self.ring.produced() < audio_target && self.ring.pending() < audio_cap {
                let s = match self.bus.apu_mut() {
                    Some(apu) => apu.sample_tick(),
                    None => 0,
                };
                self.ring.push(s); // Step 10: APU drives the ring
            }
            // Step 10: sound-FIFO refill -- run queued special-timing
            // (sound) DMA channels when the APU FIFO drops below the refill
            // threshold.
            let fifo_low = match self.bus.apu() {
                Some(apu) => apu.fifo_low(),
                None => false,
            };
            if fifo_low {
                // C++ `bus.dma().triggerSpecial()` -- the execution logic
                // lives in the Bus (dma.rs is data-only; Phase 4).
                self.bus.dma_trigger_special();
            }
        }
    }

    /// Run exactly one frame (Ppu::kFrameCycles). Returns cycles executed.
    /// C++ `Machine::runFrame`.
    pub fn run_frame(&mut self) -> u64 {
        let start = self.cpu.cycles;
        self.run_to_cycle(start + ppu::K_FRAME_CYCLES, 0);
        self.cpu.cycles - start
    }

    /// The PPU's 240x160 RGB555 words (Step 06). C++ `Machine::fb`.
    pub fn fb(&self) -> &[u32; K_FB_W * K_FB_H] {
        self.ppu.fb()
    }

    /// Step 11 auto-save seam: the C++ `gba_run` writes the .sav on clean
    /// exit when the cart media was written. Returns true when a file write
    /// happened (dirty media AND the write succeeded).
    pub fn flush_sav(&mut self) -> bool {
        let path = self.sav_path.clone();
        let cart = self.bus.cart_save_mut();
        if cart.dirty() {
            cart.save_file(&path)
        } else {
            false
        }
    }

    /// Step 12: serialize the full machine state (C++ `savestate::save`).
    pub fn save_state_blob(&mut self) -> Vec<u8> {
        let mut w = crate::savestate::Writer::new();
        crate::savestate::save(&mut self.bus, &self.cpu, &self.ppu, &mut w);
        w.buf
    }

    /// Step 12: restore a blob (C++ `savestate::load`). Rust divergence: the
    /// Bus PPU sync snapshot is rebuilt right after a successful load (the
    /// C++ reads the PPU live through a pointer; without the resync the first
    /// CPU instruction boundary would see stale DISPSTAT/VCOUNT).
    pub fn load_state_blob(&mut self, blob: &[u8]) -> Result<(), String> {
        crate::savestate::load(&mut self.bus, &mut self.cpu, &mut self.ppu, blob)?;
        self.bus
            .set_ppu_sync(self.ppu.dispstat_flags(), self.ppu.line());
        // The audio ring is not part of the blob, but the pump gates
        // production on ring.produced() < cpu.cycles / 350 -- the
        // restored cycles go backwards while produced() is monotonic,
        // so without resync the pump would stall until the run caught
        // up with the pre-load position (sound lost after load).
        self.ring.resync(self.cpu.cycles / 350);
        Ok(())
    }

    /// Step 12: C++ `savestate::saveFile`.
    pub fn save_state_file(&mut self, path: &str) -> Result<(), String> {
        crate::savestate::save_file(path, &mut self.bus, &self.cpu, &self.ppu)
    }

    /// Step 12: C++ `savestate::loadFile` (incl. the snapshot resync of
    /// [`Machine::load_state_blob`]).
    pub fn load_state_file(&mut self, path: &str) -> Result<(), String> {
        let blob = std::fs::read(path)
            .map_err(|_| format!("savestate: cannot open '{}' for read", path))?;
        self.load_state_blob(&blob)
    }
}

/// Heartbeat line builder (pure for testability; C++ Machine::runToCycle
/// fprintf format):
/// `[hb] cyc=%llu pc=0x%08x stub=%d r0=0x%08x r1=0x%08x sp=0x%08x cpsr=0x%02x ie=0x%02x if=0x%02x im=%d`
#[allow(clippy::too_many_arguments)]
pub fn heartbeat_line(
    cycles: u64,
    pc: u32,
    in_stub: bool,
    r: &[u32; 16],
    cpsr_lo: u32,
    ie: u16,
    iff: u16,
    im: u16,
) -> String {
    format!(
        "[hb] cyc={} pc=0x{:08x} stub={} r0=0x{:08x} r1=0x{:08x} sp=0x{:08x} cpsr=0x{:02x} ie=0x{:02x} if=0x{:02x} im={}",
        cycles,
        pc,
        in_stub as i32,
        r[0],
        r[1],
        r[13],
        cpsr_lo,
        ie,
        iff,
        im
    )
}
