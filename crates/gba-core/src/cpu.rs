//! cpu.rs -- ARM7TDMI CPU state + ARM-mode and Thumb-mode interpreters.
//!
//! Rust rewrite of gba-emulator/src/core/cpu.{hpp,cpp} (Phase 3.1). Every
//! integer operation, flag rule and cycle count mirrors the C++ reference 1:1
//! (Parallel-Orakel): the gba-tests harness reproduces tests/golden/cpu_arm.txt
//! and cpu_thumb.txt byte-exactly, FNV-1a checksum included.
//!
//! PC model: r[15] is maintained as (address of the instruction being
//! executed) plus 8, matching ARM pipeline semantics. The interpreter fetches
//! from r[15]-8, computes an explicit `next` fetch address for branches / PC
//! writes, and on exit stores r[15] = next + 8. Instructions that read PC
//! observe r[15].
//! Thumb note: real Thumb PC = addr+4; here r[15] still == addr+8, so Thumb
//! PC-relative operands use (r[15]-4) == addr+4.
//!
//! Encoding provenance (inherited from the C++ reference): ARM/Thumb encodings
//! were derived with keystone-engine 0.9.2 + capstone 5.0.7 and cross-checked
//! by round-trip disassembly. NOTHING here is verified against real ARM
//! hardware -- keystone-derived: multiply field mapping, MRS/MSR/SWP "misc"
//! discriminators, Thumb DP flag details, BL imm11-only decode, LSR/ASR
//! imm5==0 behaviour.
//!
//! The Bus is passed as `&mut B where B: MemBus` to every method that touches
//! memory (the C++ `Bus*` member becomes an explicit parameter -- no lifetimes,
//! no raw pointers; Machine/Bus wiring happens in Phase 3.2/3.3).
//!
//! Savestate (de)serialization lands with the Machine port (Phase 3.3): the
//! C++ Cpu::saveState/loadState live in savestate.cpp and need the Writer/Reader
//! types from savestate.hpp.

use crate::bus::MemBus;

// ---------------- processor mode constants (Cpu enum in cpu.hpp) -----------
pub const MODE_USR: u32 = 0x10;
pub const MODE_FIQ: u32 = 0x11;
pub const MODE_IRQ: u32 = 0x12;
pub const MODE_SVC: u32 = 0x13;
pub const MODE_ABT: u32 = 0x17;
pub const MODE_UND: u32 = 0x1B;

/// Trace hook: (pc, raw word/halfword, registers, cpsr). Default None = off.
/// The C++ raw function pointer relied on zeroed stack slots (a latent UB the
/// Step 14 Machine refactor exposed); here it is an owned, explicitly-none
/// boxed closure.
pub type TraceFn = Box<dyn FnMut(u32, u32, &[u32; 16], u32)>;

pub struct Cpu {
    /// r13=sp r14=lr r15=pc (r15 == fetch_addr + 8)
    pub r: [u32; 16],
    /// N/Z/C/V clear, SVC mode (0x13), IRQ+FIQ masked
    pub cpsr: u32,
    /// T state; BX / exceptions / SPSR-restore set this
    pub thumb: bool,
    pub cycles: u64,

    // SPSR per banked mode (saved CPSR on entry). Bank index: USR=0, FIQ=1,
    // IRQ=2, SVC=3, ABT=4, UND=5.
    pub spsr_bank: [u32; 6],
    /// Per-mode LR bank (r14). An exception overwrites the target mode's r14.
    pub r14_bank: [u32; 6],
    /// Per-mode SP bank (r13). Reset seeds every bank with the hardware reset
    /// value 0x03007FE0 (GBATEK SP_irq), so a mode the game never initializes
    /// still has a valid IWRAM stack. USR/System share slot 0.
    pub sp_bank: [u32; 6],

    /// GBA master enable (internal; no MMIO bit). Synced from 0x04000208 at
    /// every instruction boundary.
    pub ime: bool,
    /// ei() raises ime at the NEXT instruction boundary
    pub ei_pending: bool,
    /// HALT mode (GBATEK 0x04000301 HALTCNT). While set the CPU executes
    /// nothing; it wakes when (IE & IF) != 0.
    pub halted: bool,

    /// BIOS-less bridge: native IntrWait flags word (SWI 0x04/0x05). The
    /// retail BIOS IRQ dispatcher ORs every dispatched interrupt into a flags
    /// word that IntrWait polls and acks (emibios `intr_wait.s` polls
    /// 0x03FFFFF8; emibios's own `exception_irq` never sets it -- the word
    /// there is only meaningful to games that replicate the BIOS contract).
    /// Here the word is a CPU field, OR-ed in `poll_irq` at dispatch time.
    /// Transient by design: NOT part of the savestate (the C++ reference has
    /// no such service; the golden blob layout must stay byte-exact).
    pub intr_flag_word: u16,
    /// A parked IntrWait/VBlankIntrWait wait loop. The resume gate in `step`
    /// runs emibios `.intr_wait_check` when the CPU is back at the SVC shim
    /// boundary after an IRQ handler returned.
    pub intr_wait_active: bool,
    /// The flags (r1) the parked IntrWait waits for; VBlankIntrWait: bit 0.
    pub intr_wait_mask: u16,

    /// Exception vectors live at vectorBase + {SWI 0x08, IRQ 0x18, FIQ 0x1C}.
    /// Real hardware: vectorBase == 0 (BIOS at 0x00000000). Test hook: the
    /// harness points vectorBase at EWRAM and installs a handler there.
    pub vector_base: u32,

    pub trace_instr: Option<TraceFn>,
    /// Unimplemented native-SWI dispatches (r15-at-call, number), capped at
    /// 256 entries. Consumed by the debug logger (debuglog.rs); never part
    /// of the savestate blob.
    pub swi_unimpl: Vec<(u32, u8)>,
}

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Cpu {
    /// Mirrors the C++ in-class member initializers (cpsr default 0xD3).
    pub fn new() -> Self {
        Cpu {
            r: [0; 16],
            cpsr: 0xD3,
            thumb: false,
            cycles: 0,
            spsr_bank: [0; 6],
            r14_bank: [0; 6],
            sp_bank: [0; 6],
            ime: false,
            ei_pending: false,
            halted: false,
            intr_flag_word: 0,
            intr_wait_active: false,
            intr_wait_mask: 0,
            vector_base: 0,
            trace_instr: None,
            swi_unimpl: Vec::new(),
        }
    }

    // --- processor modes ---------------------------------------------------
    pub fn mode(&self) -> u32 {
        self.cpsr & 0x1F
    }

    pub fn set_mode(&mut self, m: u32) {
        self.cpsr = (self.cpsr & !0x1F) | m;
    }

    /// Bank index for the per-mode SPSR/LR/SP arrays. Unknown modes -> 0.
    pub fn bank_idx(m: u32) -> usize {
        match m {
            MODE_FIQ => 1,
            MODE_IRQ => 2,
            MODE_SVC => 3,
            MODE_ABT => 4,
            MODE_UND => 5,
            _ => 0, // USR (0x10) and anything else -> slot 0
        }
    }

    /// Swap the active processor mode, banking the outgoing mode's r13/r14 and
    /// loading the incoming mode's r13/r14. No-op when unchanged. On real ARM
    /// every privileged mode owns its own SP -- without banking, the game's
    /// IRQ handler pushes onto the interrupted mode's stack and corrupts
    /// frames below SP (the SpongeBob tile-copy corruption root cause).
    pub fn switch_mode(&mut self, new_mode: u32) {
        let old = self.mode();
        if old == new_mode {
            return;
        }
        let ob = Self::bank_idx(old);
        let nb = Self::bank_idx(new_mode);
        self.sp_bank[ob] = self.r[13]; // save outgoing SP
        self.r14_bank[ob] = self.r[14]; // save outgoing LR
        self.cpsr = (self.cpsr & !0x1F) | new_mode; // switch mode bits
        self.r[13] = self.sp_bank[nb]; // load incoming SP
        self.r[14] = self.r14_bank[nb]; // load incoming LR
    }

    // --- CPSR condition flags ----------------------------------------------
    pub fn flag_n(&self) -> bool {
        (self.cpsr >> 31) & 1 != 0
    }
    pub fn flag_z(&self) -> bool {
        (self.cpsr >> 30) & 1 != 0
    }
    pub fn flag_c(&self) -> bool {
        (self.cpsr >> 29) & 1 != 0
    }
    pub fn flag_v(&self) -> bool {
        (self.cpsr >> 28) & 1 != 0
    }

    pub fn set_flags(&mut self, n: bool, z: bool, c: bool, v: bool) {
        self.cpsr = (self.cpsr & 0x0FFF_FFFF)
            | ((n as u32) << 31)
            | ((z as u32) << 30)
            | ((c as u32) << 29)
            | ((v as u32) << 28);
    }

    /// Condition-code evaluation (bits[31:28]); cond 0xE/0xF treat AL.
    pub fn cond_holds(&self, cond: u32) -> bool {
        let (n, z, c, v) = (self.flag_n(), self.flag_z(), self.flag_c(), self.flag_v());
        match cond & 0xF {
            0b0000 => z,
            0b0001 => !z,
            0b0010 => c,
            0b0011 => !c,
            0b0100 => n,
            0b0101 => !n,
            0b0110 => v,
            0b0111 => !v,
            0b1000 => c && !z,
            0b1001 => !c || z,
            0b1010 => n == v,
            0b1011 => n != v,
            0b1100 => !z && (n == v),
            0b1101 => z || (n != v),
            _ => true, // 0xE AL; 0xF (NV) treated AL (Step 04 convention)
        }
    }

    /// Reset to GBA boot state: PC = romBase + 8 (boot skips the vector
    /// table), IRQ/FIQ masked, all GP regs 0. Boot mode defaults to USER
    /// (0x10) so a retail `bl wrapper; swi; mov pc,lr` BIOS call does not
    /// clobber its own link register; GBA_BOOT_MODE (C-strtol base 0)
    /// overrides for A/B testing.
    pub fn reset(&mut self, rom_base: u32) {
        self.r = [0; 16];
        self.r14_bank = [0; 6]; // fresh LR banks
                                // Seed every SP bank with the hardware reset value (GBATEK:
                                // SP_irq = 0x03007FE0 at reset).
        self.sp_bank = [0x0300_7FE0; 6];
        let mut boot_mode: u32 = 0x10; // USER (0x10) + IRQ/FIQ masked
        if let Ok(e) = std::env::var("GBA_BOOT_MODE") {
            if let Some(v) = parse_c_long(&e) {
                if (0..=0x1F).contains(&v) {
                    boot_mode = v as u32;
                }
            }
        }
        self.cpsr = boot_mode | 0xC0; // boot mode + IRQ/FIQ masked (0xC0)
        self.thumb = false;
        self.cycles = 0;
        self.r[13] = 0x0300_7F00; // sp: top of EWRAM (documented choice)
        self.r[15] = rom_base.wrapping_add(8); // GBA boot: past the vector table
        self.ime = false; // fresh interrupt state (harnesses reuse one Cpu)
        self.ei_pending = false;
        self.halted = false;
        self.intr_flag_word = 0;
        self.intr_wait_active = false;
        self.intr_wait_mask = 0;
    }

    // --- interrupt master enable + EI delay (gboy lesson) -------------------
    pub fn ei(&mut self) {
        self.ei_pending = true;
    }

    pub fn di<B: MemBus>(&mut self, bus: &mut B) {
        self.ei_pending = false;
        self.ime = false;
        // Mirror the disable into the IME register so the per-boundary sync in
        // step() cannot resurrect it (and a stale MMIO=1 from a previous test
        // case cannot leak into this one -- handRun reuses one Bus).
        bus.write16(0x0400_0208, 0, self.r[15]);
    }

    /// IRQ dispatch at an instruction boundary. Returns true when an exception
    /// was taken. Requires ime && !(cpsr.I). IE/IF read from MMIO
    /// (0x04000200 / 0x04000202, GBATEK). All IRQ bits share vector 0x18.
    /// LR_irq = (not-yet-executed addr)+4.
    pub fn poll_irq<B: MemBus>(&mut self, bus: &mut B) -> bool {
        if !self.ime {
            return false;
        }
        if self.cpsr & 0x80 != 0 {
            return false; // CPSR.I masks IRQ
        }
        let ie = bus.read16(0x0400_0200, 0, false);
        let iflg = bus.read16(0x0400_0202, 0, false);
        if (ie & iflg) == 0 {
            return false;
        }
        // BIOS-less bridge: mirror the retail BIOS IRQ dispatcher, which
        // records each dispatched interrupt in the IntrWait flags word. Bits
        // accumulate (sticky) until an IntrWait acks them -- that is exactly
        // the contract games rely on; VBlankIntrWait passes r0 = 1 to discard
        // stale flags before waiting for a fresh one.
        self.intr_flag_word |= (ie & iflg & 0xFF) as u16;
        let not_executed = self.r[15].wrapping_sub(8); // the instruction about to run
        if std::env::var_os("GBA_IWAIT_DEBUG").is_some() {
            eprintln!(
                "[iwait] poll_irq TAKE r15={:08x} ne={:08x} ie={:04x} if={:04x} word={:04x} iw_active={}",
                self.r[15], not_executed, ie, iflg, self.intr_flag_word, self.intr_wait_active
            );
        }
        self.enter_exception(
            self.vector_base.wrapping_add(0x18),
            MODE_IRQ,
            true,  // setI
            false, // setF
            not_executed.wrapping_add(4),
        );
        true
    }

    /// emibios `.intr_wait_check` (the IntrWait wait-loop body): IME = 0,
    /// read the flags word, ack the matched bits, IME = 1. Returns true when
    /// a waited flag matched -- the caller returns to the ROM then, with
    /// r0 = matched and r3 = 0 set here (emibios: "r0 = matched flags,
    /// r1 unchanged, r3 = 0"). Otherwise the caller re-halts.
    fn intr_wait_check<B: MemBus>(&mut self, bus: &mut B) -> bool {
        bus.write16(0x0400_0208, 0, self.r[15]); // IME = 0 (emibios strb r3)
        let matched = self.intr_wait_mask & self.intr_flag_word;
        if std::env::var_os("GBA_IWAIT_DEBUG").is_some() {
            eprintln!(
                "[iwait] check r15={:08x} mask={:04x} word={:04x} matched={:04x}",
                self.r[15], self.intr_wait_mask, self.intr_flag_word, matched
            );
        }
        if matched != 0 {
            self.intr_flag_word &= !matched; // ack (emibios bicne/strhne)
        }
        bus.write16(0x0400_0208, 1, self.r[15]); // IME = 1 (emibios strb r4)
        if matched != 0 {
            self.r[0] = matched as u32;
            self.r[3] = 0;
            self.intr_wait_active = false;
            true
        } else {
            false
        }
    }

    /// Take an exception: save CPSR into the NEW mode's SPSR (with the T bit
    /// carried in CPSR bit 24 -- emulator convention), switch mode, force ARM
    /// state (thumb=false, T=0), write the banked LR, jump to `vector`.
    pub fn enter_exception(
        &mut self,
        vector: u32,
        new_mode: u32,
        set_i: bool,
        set_f: bool,
        ret_addr: u32,
    ) {
        let mut saved = self.cpsr;
        if self.thumb {
            saved |= 1 << 24;
        } else {
            saved &= !(1 << 24);
        }
        self.spsr_bank[Self::bank_idx(new_mode)] = saved; // SPSR of the NEW mode
        self.switch_mode(new_mode); // bank outgoing r14
        self.cpsr &= !(1 << 24); // T=0 (ARM state on entry)
        if set_i {
            self.cpsr |= 0x80;
        }
        if set_f {
            self.cpsr |= 0x40;
        }
        self.thumb = false;
        self.r[14] = ret_addr;
        self.r[15] = vector.wrapping_add(8); // fetch resumes at `vector`
    }

    /// Exception return helper: a MOVS/SUBS that writes PC in a banked mode
    /// restores CPSR from that mode's SPSR (and re-syncs the thumb flag).
    pub fn restore_cpsr_on_return(&mut self) {
        let v = self.spsr_bank[Self::bank_idx(self.mode())];
        let target = v & 0x1F;
        let cur = self.mode();
        if cur != target {
            // bank exception SP+LR back
            let cb = Self::bank_idx(cur);
            let tb = Self::bank_idx(target);
            self.sp_bank[cb] = self.r[13];
            self.r14_bank[cb] = self.r[14];
            self.r[13] = self.sp_bank[tb];
            self.r[14] = self.r14_bank[tb];
        }
        self.cpsr = v;
        self.thumb = (v >> 24) & 1 != 0; // re-sync T state
    }

    /// Native SWI #6 (Div) -- BIOS-less bridge (Step 06).
    /// Retail semantics: r0 = Number / Divisor (signed, truncates toward
    /// zero), r1 = Number % Divisor (sign of dividend), r3 = |quotient|.
    /// Div-by-zero: retail hangs for |Number| >= 2; we leave the registers
    /// unchanged. INT32_MIN / -1 wraps to 0x80000000 like the hardware.
    pub fn svc_div(&mut self) {
        let a = self.r[0] as i32;
        let b = self.r[1] as i32;
        if b == 0 {
            // emibios div.s `.div_by_zero` -> `.div_q01` (matches retail BIOS):
            // |Number| <= 1 returns the pinned tuple (r0 = sign-applied 1,
            // r1 = Number, r3 = 1); |Number| >= 2 hangs (`.div_freeze`). We
            // reproduce the returning case exactly (the SWITESTS Div zero[]
            // pins: div(0,0)=(1,0,1), div(1,0)=(1,1,1), div(-1,0)=(-1,-1,1)).
            // The hanging case is left as registers-unchanged -- a documented
            // deviation: no test or game relies on a divide-by-zero hang, and
            // hanging the BIOS-less bridge would turn a debuggable state into
            // a frozen emulator.
            if a.unsigned_abs() <= 1 {
                self.r[0] = if a < 0 { 0xFFFF_FFFF } else { 1 };
                self.r[1] = a as u32;
                self.r[3] = 1;
            }
            return;
        }
        let (q, rem) = if a == i32::MIN && b == -1 {
            (i32::MIN, 0) // overflow wrap
        } else {
            (a.wrapping_div(b), a.wrapping_rem(b))
        };
        self.r[0] = q as u32;
        self.r[1] = rem as u32;
        // |q|: unsigned_abs() avoids the debug-build negation overflow on
        // q == i32::MIN (the MIN / -1 wrap case); value is identical.
        self.r[3] = if q < 0 { q.unsigned_abs() } else { q as u32 };
    }

    // ---------------- instruction boundary ---------------------------------
    /// Every instruction boundary: (1) sync the IME register (0x04000208)
    /// into the ime member, (2) dispatch a pending IRQ if IME is set and
    /// CPSR.I is clear, (3) apply a deferred ei() raise and persist it,
    /// (4) execute one instruction. The EI-delay models the gboy lesson:
    /// ei() does not raise IME until AFTER this boundary's poll.
    ///
    /// Returns cycles consumed by this instruction.
    pub fn step<B: MemBus>(&mut self, bus: &mut B) -> u32 {
        // On the GBA, IME is a pure MMIO register (0x04000208) -- there is no
        // EI/DI instruction. Sync it first so a game's register write takes
        // effect at the very next boundary's poll; the ei() test hook still
        // gets exactly one deferred raise that lands after the poll.
        self.ime = (bus.read16(0x0400_0208, self.r[15], false) & 1) != 0;
        // HALT mode: a HALTCNT write latched a halt request on the Bus; the
        // CPU picks it up at the next boundary and pauses. While paused it
        // advances the master clock in line-sized slices without executing
        // anything. An enabled, pending IRQ ((IE & IF) != 0) wakes it.
        if bus.consume_halt() {
            self.halted = true;
        }
        // IntrWait resume gate (BIOS-less bridge): an IRQ that wakes a parked
        // IntrWait dispatches its handler, which returns to the SVC shim
        // (not_executed = the shim fetch). At that boundary -- r[15] ==
        // vector_base + 16, i.e. the shim at +8 is the next fetch -- run
        // emibios `.intr_wait_check`: ack a matched flag and return to the
        // ROM (r0 = matched, r3 = 0), or re-halt. The gate cannot fire while
        // the handler runs (r[15] then sits in the IRQ vector range) nor
        // while parked (halted). Documented edge: a game whose IRQ handler
        // itself issues an SWI while an IntrWait is parked sees that nested
        // service's r0/r3 acked; the real BIOS runs the wait loop from the
        // stack instead. Not observed in any test or commercial ROM trace.
        if std::env::var_os("GBA_IWAIT_DEBUG").is_some() && self.intr_wait_active {
            eprintln!(
                "[iwait] gate r15={:08x} need={:08x} halted={} active={}",
                self.r[15], self.vector_base.wrapping_add(16), self.halted, self.intr_wait_active
            );
        }
        if self.intr_wait_active
            && !self.halted
            && self.r[15] == self.vector_base.wrapping_add(16)
        {
            if !self.intr_wait_check(bus) {
                self.halted = true; // emibios .intr_wait_rehalt
                const K_HALT_SLICE: u32 = 1232;
                self.cycles += K_HALT_SLICE as u64;
                return K_HALT_SLICE;
            }
            // matched: fall through; the handler already acked IF, so
            // poll_irq stays quiet and the shim returns to the ROM with
            // r0/r3 set.
        }
        if self.halted {
            let ie = bus.read16(0x0400_0200, self.r[15], false);
            let iflg = bus.read16(0x0400_0202, self.r[15], false);
            // emibios VBlankIntrWait polls the pending flag directly -- it does
            // NOT require IE. While an IntrWait is parked, record the matching
            // pending bit into intr_flag_word and wake, WITHOUT dispatching an
            // IRQ handler (IE may be 0; the SVC-shim return contract needs the
            // gate to consume the flag, not poll_irq). The resume gate at the
            // top of step() then runs intr_wait_check and returns to the ROM.
            if self.intr_wait_active {
                let m = self.intr_wait_mask;
                self.intr_flag_word |= (iflg & m) as u16;
                if (self.intr_flag_word & m) != 0 {
                    // Woken IE-independently. Return a halt slice; the next
                    // step()'s resume gate runs intr_wait_check and returns
                    // to the ROM (r0 = matched, r3 = 0). Do NOT fall through
                    // to the (ie & iflg) re-halt below (IE may be 0).
                    self.halted = false;
                    const K_HALT_SLICE: u32 = 1232;
                    self.cycles += K_HALT_SLICE as u64;
                    return K_HALT_SLICE;
                }
            }
            if halt_debug() {
                eprintln!(
                    "[halt] ie=0x{:02x} if=0x{:02x} wake={}",
                    ie,
                    iflg,
                    (ie & iflg) != 0
                );
            }
            if (ie & iflg) == 0 {
                const K_HALT_SLICE: u32 = 1232; // one PPU line (Ppu::kLineCycles)
                self.cycles += K_HALT_SLICE as u64;
                return K_HALT_SLICE;
            }
            self.halted = false; // woken: fall through to poll_irq
        }
        if self.poll_irq(bus) {
            self.cycles += 3;
            return 3; // exception entry cost (documented choice)
        }
        if self.ei_pending {
            self.ei_pending = false;
            self.ime = true;
            // Persist the raise into the register, or the next boundary's sync
            // (which reads MMIO=0) would cancel it before it is ever polled.
            bus.write16(0x0400_0208, 1, self.r[15]);
        }
        if self.thumb {
            self.step_thumb(bus)
        } else {
            self.step_arm(bus)
        }
    }

    // ---------------- ARM-mode interpreter (Step 04 + SWI) ------------------
    pub fn step_arm<B: MemBus>(&mut self, bus: &mut B) -> u32 {
        let addr = self.r[15].wrapping_sub(8);
        let w = bus.read32(addr, addr, false); // fetch, trace-bypassed
        let mut next = addr.wrapping_add(4);
        let mut cost: u32 = 1;
        let mut exception_taken = false;

        if let Some(f) = self.trace_instr.as_mut() {
            f(addr, w, &self.r, self.cpsr);
        }

        let cond = (w >> 28) & 0xF;
        let exec = self.cond_holds(cond);
        let b27_24 = (w >> 24) & 0xF;
        let b7_4 = (w >> 4) & 0xF;

        if exec {
            if b27_24 == 0 && b7_4 == 9 {
                // ================= multiply family =================
                // Field map verified against keystone+capstone (ARMv4T):
                // Rn=[3:0], Rm=[11:8]. 32-bit MUL/MLA: Rd=[19:16], addend
                // Ra=[15:12]. 64-bit UMULL/SMULL/UMLAL/SMLAL (bit23=1):
                // RdLo=[15:12], RdHi=[19:16], bit22=signed, bit21=accumulate.
                let rn = w & 0xF;
                let rm = (w >> 8) & 0xF;
                let f15_12 = (w >> 12) & 0xF;
                let f19_16 = (w >> 16) & 0xF;
                if (w >> 23) & 1 != 0 {
                    let signed_ = (w >> 22) & 1 != 0;
                    let accum = (w >> 21) & 1 != 0;
                    let x = if signed_ {
                        self.r[rn as usize] as i32 as i64
                    } else {
                        self.r[rn as usize] as i64
                    };
                    let y = if signed_ {
                        self.r[rm as usize] as i32 as i64
                    } else {
                        self.r[rm as usize] as i64
                    };
                    let prod = (x.wrapping_mul(y)) as u64;
                    if accum {
                        let cur = ((self.r[f19_16 as usize] as u64) << 32)
                            | self.r[f15_12 as usize] as u64;
                        let cur = cur.wrapping_add(prod);
                        self.r[f15_12 as usize] = cur as u32;
                        self.r[f19_16 as usize] = (cur >> 32) as u32;
                    } else {
                        self.r[f15_12 as usize] = prod as u32;
                        self.r[f19_16 as usize] = (prod >> 32) as u32;
                    }
                    cost = 2;
                } else {
                    // 32-bit: bit21=A (accumulate), bit20=S (flags). C/V left
                    // unchanged (UNPREDICTABLE on hardware for MUL/MLA with S).
                    let a = (w >> 21) & 1 != 0;
                    let s = (w >> 20) & 1 != 0;
                    let mut res = (self.r[rn as usize] as u64 * self.r[rm as usize] as u64) as u32;
                    if a {
                        res = res.wrapping_add(self.r[f15_12 as usize]);
                    }
                    self.r[f19_16 as usize] = res;
                    if s {
                        self.set_flags(
                            (res >> 31) & 1 != 0,
                            res == 0,
                            self.flag_c(),
                            self.flag_v(),
                        );
                    }
                    cost = 1;
                }
            } else if ((w >> 25) & 7) == 4 {
                // ================= LDM / STM =================
                // bit22 = S/^ : for LDM with PC in the register list the CPSR
                // is loaded from the PC memory word (LDM{...}^).
                let pre = (w >> 24) & 1 != 0;
                let up = (w >> 23) & 1 != 0;
                let s_bit = (w >> 22) & 1 != 0;
                let wb = (w >> 21) & 1 != 0;
                let load = (w >> 20) & 1 != 0;
                let rn_idx = (w >> 16) & 0xF;
                let rn = self.r[rn_idx as usize];
                let list = w & 0xFFFF;
                let n = list.count_ones();
                // ARM LDM/STM register<->address mapping: the register list
                // (ascending) maps onto a contiguous block of N words
                // (ascending): the LOWEST-numbered register lives at the
                // LOWEST address in every variant. P/U only select the block's
                // position relative to Rn.
                let (lo, wback) = if n == 0 {
                    // empty list: UNPREDICTABLE, leave Rn
                    (rn, rn)
                } else if up {
                    (
                        if pre { rn.wrapping_add(4) } else { rn },
                        rn.wrapping_add(4 * n),
                    )
                } else {
                    let lo = if pre {
                        rn.wrapping_sub(4 * n)
                    } else {
                        rn.wrapping_sub(4 * (n - 1))
                    };
                    (lo, lo)
                };
                let mut cur = lo;
                let mut pc_val = 0u32;
                let mut pc_in = false;
                for reg in 0..16u32 {
                    if list & (1 << reg) == 0 {
                        continue;
                    }
                    if load {
                        let v = bus.read32(cur, addr, true);
                        if reg == 15 {
                            pc_val = v;
                            pc_in = true;
                        } else {
                            self.r[reg as usize] = v;
                        }
                    } else {
                        bus.write32(
                            cur,
                            if reg == 15 {
                                self.r[15]
                            } else {
                                self.r[reg as usize]
                            },
                            addr,
                        );
                    }
                    cur = cur.wrapping_add(4); // always ascending inside the block
                }
                // LDMIA with the base register in the list: the LOADED
                // value wins, the writeback is suppressed. The SpongeBob
                // sound mixer relies on this: `ldm r0!, {r0, r1, r2, r3}`
                // loads the channel-array pointer into r0 and reads
                // channel structs from it next; a writeback here would
                // clobber r0 with the old base+16 and the mixer would
                // convert flag words instead of audio. (LDMDB keeps the
                // writeback: stack epilogues `ldmdb r11!, {..., r11, lr}`
                // rely on the advanced base.)
                if wb && !(load && up && !pre && (list & (1 << rn_idx)) != 0) {
                    self.r[rn_idx as usize] = wback;
                }
                if load && pc_in {
                    next = pc_val; // standard LDM branch to the PC word
                    if s_bit {
                        self.cpsr = pc_val; // LDM^: CPSR sourced from the PC word
                    }
                }
                cost = 1 + n;
            } else if ((w >> 26) & 3) == 1 {
                // ============ single transfer: word / byte ============
                // bits[27:26]==01. bit25 selects immediate(0)/register(1).
                let u = (w >> 23) & 1 != 0;
                let b = (w >> 22) & 1 != 0;
                let wb = (w >> 21) & 1 != 0;
                let l = (w >> 20) & 1 != 0;
                let p = (w >> 24) & 1 != 0;
                let rn_idx = (w >> 16) & 0xF;
                let rt = (w >> 12) & 0xF;
                let rn = self.r[rn_idx as usize];
                let (offset, mem_addr) = if (w >> 25) & 1 != 0 {
                    // register offset: Rm=[3:0], shift type=[6:5], amount=[11:7]
                    let rm = w & 0xF;
                    let ty = (w >> 5) & 3;
                    let amt = (w >> 7) & 0x1F;
                    let (off, _dummy) = barrel_shift(self.r[rm as usize], ty, amt, self.flag_c());
                    if p {
                        (
                            off,
                            if u {
                                rn.wrapping_add(off)
                            } else {
                                rn.wrapping_sub(off)
                            },
                        )
                    } else {
                        // post-index register offset (bit24=0, e.g. clang's
                        // `str r0, [r1], r2` = 0xE6810002; mGBA decoder-arm.c
                        // decodes the POST_INCREMENT|WRITEBACK form): the access
                        // happens at [Rn]; Rn is updated after the access.
                        (off, rn)
                    }
                } else {
                    let off = w & 0xFFF;
                    (
                        off,
                        if p {
                            if u {
                                rn.wrapping_add(off)
                            } else {
                                rn.wrapping_sub(off)
                            }
                        } else {
                            rn
                        },
                    )
                };
                let result;
                if l {
                    result = if b {
                        bus.read8(mem_addr, addr, true) as u32
                    } else {
                        bus.read32(mem_addr, addr, true)
                    };
                    if rt == 15 {
                        next = result;
                    } else {
                        self.r[rt as usize] = result;
                    }
                } else if b {
                    bus.write8(mem_addr, (self.r[rt as usize] & 0xFF) as u8, addr);
                } else {
                    bus.write32(mem_addr, self.r[rt as usize], addr);
                }
                if (w >> 25) & 1 == 0 {
                    // immediate-offset forms only
                    if !p {
                        self.r[rn_idx as usize] = if u {
                            rn.wrapping_add(offset)
                        } else {
                            rn.wrapping_sub(offset)
                        }; // post: always
                    } else if wb {
                        self.r[rn_idx as usize] = mem_addr; // pre: if W
                    }
                } else if !p {
                    // post-index register offset (bit24=0): Rn := Rn +/- offset,
                    // always written back (mGBA: POST_INCREMENT|WRITEBACK,
                    // independent of bit21). Gold: clang `str r0, [r1], r2` =
                    // 0xE6810002, mGBA fmt=10A5 (POST|WB|REGISTER_OFFSET).
                    self.r[rn_idx as usize] = if u {
                        rn.wrapping_add(offset)
                    } else {
                        rn.wrapping_sub(offset)
                    };
                } else if wb {
                    // register-offset form with W (bit 21): Rn := accessed address.
                    // Gold: mGBA decoder-arm.c block -7A- (STR,P,U,W) decodes as
                    // PRE_INCREMENT|WRITEBACK; emibios test_rom addCase() relies on
                    // `str r0, [r6, r5, lsl #2]!` writing back before strb/stmib via r6.
                    self.r[rn_idx as usize] = mem_addr;
                }
                cost = 2;
            } else if ((w >> 25) & 7) == 0
                && (w >> 22) & 1 != 0
                && (b7_4 == 0xB || b7_4 == 0xD || b7_4 == 0xF)
            {
                // ===== halfword / signed single transfer, IMMEDIATE offset =====
                // bits[27:25]=000, bit22=1, bits[7:4]=1011/1101/1111 select
                // LDRH/STRH (0xB), LDRSB (0xD), LDRSH (0xF).
                // bit24=P, bit23=U, bit21=W, bit20=L. Offset = bits[11:8]*16
                // + bits[3:0] (imm4H:imm4L, range 0x00-0xFF).
                let p = (w >> 24) & 1 != 0;
                let u = (w >> 23) & 1 != 0;
                let wb = (w >> 21) & 1 != 0;
                let l = (w >> 20) & 1 != 0;
                let rn_idx = (w >> 16) & 0xF;
                let rt = (w >> 12) & 0xF;
                let rn = self.r[rn_idx as usize];
                let offset = ((w >> 8) & 0xF) * 16 + (w & 0xF);
                let mem_addr = if p {
                    if u {
                        rn.wrapping_add(offset)
                    } else {
                        rn.wrapping_sub(offset)
                    }
                } else {
                    rn
                };
                if l {
                    let result = if b7_4 == 0xB {
                        bus.read16(mem_addr, addr, true) as u32
                    } else if b7_4 == 0xD {
                        (bus.read8(mem_addr, addr, true) as i8) as i32 as u32
                    } else {
                        (bus.read16(mem_addr, addr, true) as i16) as i32 as u32
                    };
                    if rt == 15 {
                        next = result;
                    } else {
                        self.r[rt as usize] = result;
                    }
                } else if b7_4 == 0xB {
                    bus.write16(mem_addr, (self.r[rt as usize] & 0xFFFF) as u16, addr);
                }
                if !p {
                    self.r[rn_idx as usize] = if u {
                        rn.wrapping_add(offset)
                    } else {
                        rn.wrapping_sub(offset)
                    };
                } else if wb {
                    self.r[rn_idx as usize] = mem_addr;
                }
                cost = 2;
            } else if b27_24 == 0xA || b27_24 == 0xB {
                // ================= B / BL =================
                let imm24 = w & 0xFFFFFF;
                let mut off = (imm24 << 2) as i32;
                if imm24 & 0x80_0000 != 0 {
                    off |= 0xFF00_0000u32 as i32; // sign-extend
                }
                let target = self.r[15].wrapping_add(off as u32); // r[15]==addr+8
                if b27_24 == 0xB {
                    self.r[14] = addr.wrapping_add(4);
                }
                next = target;
                cost = if b27_24 == 0xB { 3 } else { 2 };
            } else if (w >> 25) & 1 == 0
                && (w >> 22) & 1 == 0
                && ((w >> 8) & 0xF) == 0
                && (b7_4 == 0xB || b7_4 == 0xD || b7_4 == 0xF)
            {
                // ===== halfword / signed single transfer, REGISTER offset =====
                // Unified form covering bits[27:24]=0000 (E0x, post-index) and
                // 0001 (E1x, plain / pre-index). Verified against clang-19.1.7
                // round-trips + mGBA decoder-arm.c (fmt 10A5/20A5 = post-index):
                //   bit25=0 (not a DP immediate), bit22=0 (register offset),
                //   bits[11:8]=0 (halfword register forms always have [11:8]=0;
                //   excludes DP register-shift with Rs>=9, whose [7:4] would
                //   otherwise land in 0xB/0xD/0xF), bits[7:4]=1011/1101/1111
                //   (STRH/LDRH, LDRSB, LDRSH). ARMv4T has NO shifted register
                //   offset for halfword forms (clang rejects `strh r0,[r1],r2,lsl #1`).
                //   bit24=1: plain (bit21=0) / pre-index+writeback (bit21=1):
                //            addr = U ? Rn+Rm : Rn-Rm
                //   bit24=0: post-index: addr = Rn, then Rn = U ? Rn+Rm : Rn-Rm
                //            (always written back; mGBA POST_INCREMENT|WRITEBACK)
                //   bit23=U, bit20=L, Rn=[19:16], Rt=[15:12], Rm=[3:0].
                // The emibios ObjAffineSet handler's `strh r12, [r1], r3`
                // (0xE081C0B3) is exactly this form.
                let u = (w >> 23) & 1 != 0;
                let p = (w >> 24) & 1 != 0;
                let wb = (w >> 21) & 1 != 0;
                let l = (w >> 20) & 1 != 0;
                let rn_idx = (w >> 16) & 0xF;
                let rt = (w >> 12) & 0xF;
                let rm = w & 0xF;
                let rn = self.r[rn_idx as usize];
                let rm_val = self.r[rm as usize];
                let mem_addr = if p {
                    if u {
                        rn.wrapping_add(rm_val)
                    } else {
                        rn.wrapping_sub(rm_val)
                    }
                } else {
                    rn // post-index: the access happens at [Rn]
                };
                if l {
                    let result = if b7_4 == 0xB {
                        bus.read16(mem_addr, addr, true) as u32
                    } else if b7_4 == 0xD {
                        (bus.read8(mem_addr, addr, true) as i8) as i32 as u32
                    } else {
                        (bus.read16(mem_addr, addr, true) as i16) as i32 as u32
                    };
                    if rt == 15 {
                        next = result;
                    } else {
                        self.r[rt as usize] = result;
                    }
                } else if b7_4 == 0xB {
                    bus.write16(mem_addr, (self.r[rt as usize] & 0xFFFF) as u16, addr);
                }
                if !p {
                    // post-index: always write back Rn := Rn +/- Rm
                    self.r[rn_idx as usize] = if u {
                        rn.wrapping_add(rm_val)
                    } else {
                        rn.wrapping_sub(rm_val)
                    };
                } else if wb {
                    // pre-index with W (bit 21): Rn := accessed address
                    self.r[rn_idx as usize] = mem_addr;
                }
                cost = 2;
            } else if b27_24 == 0x1 {
                // ===== misc / halfword / signed (bits[27:24]==0001) =====
                if (w & 0x0FFF_FFF0) == 0x012F_FF10 {
                    let rm = w & 0xF;
                    let target = self.r[rm as usize] & !1u32;
                    self.thumb = self.r[rm as usize] & 1 != 0;
                    next = target;
                    cost = 2; // BX
                } else if (w & 0x0FFF_FFF0) == 0x012F_FF30 {
                    let rm = w & 0xF;
                    self.r[14] = addr.wrapping_add(4);
                    let target = self.r[rm as usize] & !1u32;
                    self.thumb = self.r[rm as usize] & 1 != 0;
                    next = target;
                    cost = 2; // BLX (reg)
                } else if b7_4 == 9 {
                    // SWP / SWPB: Rd=[15:12], Rn=[19:16], Rm=[3:0]; B=bit22.
                    // Atomic swap: Rd <- Mem[Rn]; Mem[Rn] <- Rm.
                    let rd = (w >> 12) & 0xF;
                    let rn = (w >> 16) & 0xF;
                    let rm = w & 0xF;
                    let mem_addr = self.r[rn as usize];
                    let loaded;
                    if (w >> 22) & 1 != 0 {
                        loaded = bus.read8(mem_addr, addr, true) as u32;
                        bus.write8(mem_addr, (self.r[rm as usize] & 0xFF) as u8, addr);
                    } else {
                        loaded = bus.read32(mem_addr, addr, true);
                        bus.write32(mem_addr, self.r[rm as usize], addr);
                    }
                    self.r[rd as usize] = loaded;
                    cost = 3;
                } else if ((w >> 24) & 0xF) == 0x1
                    && (w >> 23) & 1 == 0
                    && (w >> 21) & 1 == 0
                    && (w >> 20) & 1 == 0
                    && ((w >> 16) & 0xF) == 0xF
                    && ((w >> 4) & 0xFF) == 0
                {
                    // MRS Rd, cpsr (0xE10F0000 | Rd; keystone-verified). Strict
                    // pattern: bit22=1 selects SPSR (of the current mode);
                    // else CPSR. spsr reads not modeled (Step 05).
                    let rd = (w >> 12) & 0xF;
                    if (w >> 22) & 1 != 0 {
                        self.r[rd as usize] = self.spsr_bank[Self::bank_idx(self.mode())];
                    } else {
                        self.r[rd as usize] = self.cpsr;
                    }
                    cost = 1;
                } else if ((w >> 24) & 0xF) == 0x1
                    && (w >> 23) & 1 == 0
                    && (w >> 21) & 1 != 0
                    && (w >> 20) & 1 == 0
                    && ((w >> 12) & 0xF) == 0xF
                    && ((w >> 4) & 0xFF) == 0
                {
                    // MSR cpsr_fc, Rm (keystone-verified: cpsr_c=0xE121F000,
                    // cpsr=0xE129F000, spsr_c=0xE161F000; bit22=1 selects
                    // spsr). spsr writes are ignored (not modeled).
                    let rm = w & 0xF;
                    // Field-specifier bits[19:16]: bit0=c control, bit1=x
                    // extension, bit2=s status, bit3=f flags.
                    let mask_field = (w >> 16) & 0xF;
                    let mut mask = 0u32;
                    if mask_field & 1 != 0 {
                        mask |= 0x0000_00FF; // c: control
                    }
                    if mask_field & 2 != 0 {
                        mask |= 0x0000_FF00; // x: extension
                    }
                    if mask_field & 4 != 0 {
                        mask |= 0x00FF_0000; // s: status (bits[23:16])
                    }
                    if mask_field & 8 != 0 {
                        mask |= 0xFF00_0000; // f: flags (bits[31:24], incl. T bit 24)
                    }
                    let src = self.r[rm as usize] & mask;
                    if (w >> 22) & 1 != 0 {
                        // MSR spsr_*: write the SPSR bank of the current mode.
                        let bi = Self::bank_idx(self.mode());
                        self.spsr_bank[bi] = (self.spsr_bank[bi] & !mask) | src;
                    } else {
                        let next_cpsr = (self.cpsr & !mask) | src;
                        let new_mode = next_cpsr & 0x1F;
                        if new_mode != self.mode() {
                            // MSR wrote mode bits: swap SP+LR banks exactly
                            // like switchMode() -- Step 14b fix.
                            let ob = Self::bank_idx(self.mode());
                            let nb = Self::bank_idx(new_mode);
                            self.sp_bank[ob] = self.r[13];
                            self.r14_bank[ob] = self.r[14];
                            self.cpsr = next_cpsr;
                            self.r[13] = self.sp_bank[nb];
                            self.r[14] = self.r14_bank[nb];
                        } else {
                            self.cpsr = next_cpsr;
                        }
                    }
                    cost = 1;
                } else {
                    // fall through: register data-processing with
                    // bits[27:24]==0001 (TST/TEQ/CMP/CMN/ORR/MOV/BIC/MVN, I=0)
                    cost = self.data_processing(w, &mut next);
                }
            } else if b27_24 == 0xF {
                // ================= SWI / SVC (Step 05/06) =================
                // Software interrupt -> SVC exception. LR_svc = addr + 4.
                self.enter_exception(
                    self.vector_base.wrapping_add(0x08),
                    MODE_SVC,
                    false, // setI
                    false, // setF
                    addr.wrapping_add(4),
                );
                exception_taken = true;
                cost = 1;
                // BIOS-less native SWI service: the SWI number is the byte at
                // [lr-2] == imm24 >> 16 (retail convention `swi #(n<<16)`).
                // Routed through Cpu::svc_call (swi.rs); unimplemented numbers
                // stay a no-op (full BIOS = Step 13).
                //
                // Only when NO real BIOS is loaded: with --bios the SWI vector
                // at 0x08 transfers control to the real (emibios) handler,
                // which performs the service itself. Running the native
                // service too would clobber r0-r3 before the handler reads
                // them as inputs (double execution -> garbage results; this
                // was the white-screen cause on the --bios ROM runs).
                if !bus.has_bios() {
                    self.svc_call(((w >> 16) & 0xFF) as u8, bus);
                }
            } else {
                // ================= data processing =================
                cost = self.data_processing(w, &mut next);
            }
        }

        if !exception_taken {
            self.r[15] = next.wrapping_add(8);
        }
        self.cycles += cost as u64;
        cost
    }

    /// Register data-processing block shared by the dp fall-through and the
    /// bits[27:24]==0001 misc fall-through (identical code in the C++
    /// reference). `next` receives the branch target when Rd==PC is written.
    /// Returns the instruction cost.
    fn data_processing(&mut self, w: u32, next: &mut u32) -> u32 {
        let i = (w >> 25) & 1 != 0;
        let op = (w >> 21) & 0xF;
        let rd = (w >> 12) & 0xF;
        let rn_idx = (w >> 16) & 0xF;
        let (op2, shifter_carry) = operand2(self, w, i);
        let op1 = self.r[rn_idx as usize]; // Rn==15 reads r[15]==addr+8
        let s = (w >> 20) & 1 != 0;
        let (result, c_out, v_out) = data_alu(op, op1, op2, self.flag_c());
        let flags_only = (0b1000..=0b1011).contains(&op);
        if !flags_only && rd != 15 {
            self.r[rd as usize] = result;
        }
        if s {
            let n = (result >> 31) & 1 != 0;
            let z = result == 0;
            // mGBA isa-arm.c routes the carry flag by instruction class:
            // neutral/logical ops (AND, EOR, ORR, BIC, MVN, TST, TEQ) take C from
            // the shifter carry (_neutralS: cpsr.c = shifterCarryOut), while
            // arithmetic ops (SUB, RSB, ADD, ADC, SBC, RSC, CMP, CMN) take C/V
            // from the ALU. The previous code sent AND/EOR/ORR/BIC to the ALU
            // branch, so an EORS with a shifted register operand kept the stale
            // carry_in instead of the shifter's carry. That corrupted emibios's
            // divide-by-zero epilogue (`eors rX, rY, rZ, asr #32` + `adc`), the
            // root cause of the --bios Div/DivArm/Sqrt/ArcTan math failures.
            let neutral = matches!(
                op,
                0b0000..=0b0001 | 0b1000..=0b1001 | 0b1100..=0b1111
            );
            if neutral {
                self.set_flags(n, z, shifter_carry, self.flag_v());
            } else {
                self.set_flags(n, z, c_out, v_out);
            }
        }
        if rd == 15 && !flags_only {
            if s && self.mode() != MODE_USR {
                self.restore_cpsr_on_return(); // MOVS PC,lr
            }
            *next = result;
        }
        1 + if s { 1 } else { 0 }
    }

    // ---------------- Thumb-mode interpreter (Step 05) ----------------------
    /// 16-bit ARMv4T Thumb only (the GBA has no Thumb-2). PC model: r[15] ==
    /// addr + 8, so the real Thumb PC (addr + 4) is r[15] - 4.
    pub fn step_thumb<B: MemBus>(&mut self, bus: &mut B) -> u32 {
        let addr = self.r[15].wrapping_sub(8); // address of this halfword
        let hw = bus.read16(addr, addr, false) as u32; // fetch, trace-bypassed
        let mut next = addr.wrapping_add(2);
        let mut cost: u32 = 1;
        let mut exception_taken = false;
        if let Some(f) = self.trace_instr.as_mut() {
            f(addr, hw, &self.r, self.cpsr);
        }

        let pc_base = self.r[15].wrapping_sub(4); // real Thumb PC = addr + 4
        let op11 = hw >> 11; // bits[15:11]

        // ---- MOV imm8 (00100): flags unchanged ----
        if (hw & 0xF800) == 0x2000 {
            self.r[((hw >> 8) & 7) as usize] = hw & 0xFF;
        }
        // ---- CMP imm8 (00101): Rn - imm8, flags ----
        else if (hw & 0xF800) == 0x2800 {
            let rn = ((hw >> 8) & 7) as usize;
            let imm = hw & 0xFF;
            let a = self.r[rn];
            let res = a.wrapping_sub(imm);
            self.set_flags(
                (res >> 31) & 1 != 0,
                res == 0,
                a >= imm,
                ovf_sub(a, imm, res),
            );
        }
        // ---- ADD imm8 (00110): Rd + imm8 (N/Z set; C/V kept -- capstone shows
        //      "adds"; narrow-form flag detail flagged for Step 13) ----
        else if (hw & 0xF800) == 0x3000 {
            let rd = ((hw >> 8) & 7) as usize;
            let imm = hw & 0xFF;
            let res = self.r[rd].wrapping_add(imm);
            self.set_flags((res >> 31) & 1 != 0, res == 0, self.flag_c(), self.flag_v());
            self.r[rd] = res;
        }
        // ---- SUB imm8 (00111): Rd - imm8, flags ----
        else if (hw & 0xF800) == 0x3800 {
            let rd = ((hw >> 8) & 7) as usize;
            let imm = hw & 0xFF;
            let a = self.r[rd];
            let res = a.wrapping_sub(imm);
            self.set_flags(
                (res >> 31) & 1 != 0,
                res == 0,
                a >= imm,
                ovf_sub(a, imm, res),
            );
            self.r[rd] = res;
        }
        // ---- LSL/LSR/ASR imm5 (op11 = 00000/00001/00010) ----
        else if op11 <= 2 {
            let ty = op11;
            let imm5 = (hw >> 6) & 0x1F;
            let rn = ((hw >> 3) & 7) as usize;
            let rd = (hw & 7) as usize;
            let mut val = self.r[rn];
            let mut carry = self.flag_c();
            if ty == 0 {
                // LSL
                if imm5 == 0 {
                    // shift by 0: carry unchanged (gboy lesson)
                } else if imm5 >= 32 {
                    carry = false;
                    val = 0;
                } else {
                    carry = (val >> (32 - imm5)) & 1 != 0;
                    val = val.wrapping_shl(imm5);
                }
            } else if ty == 1 {
                // LSR
                if imm5 == 0 {
                    // carry unchanged
                } else if imm5 >= 32 {
                    carry = false;
                    val = 0;
                } else {
                    carry = (val >> (imm5 - 1)) & 1 != 0;
                    val = val.wrapping_shr(imm5);
                }
            } else {
                // ASR
                if imm5 == 0 {
                    // carry unchanged
                } else if imm5 >= 32 {
                    carry = (val >> 31) & 1 != 0;
                    val = if val & 0x8000_0000 != 0 {
                        0xFFFF_FFFF
                    } else {
                        0
                    };
                } else {
                    carry = (val >> (imm5 - 1)) & 1 != 0;
                    val = (val as i32 >> imm5) as u32;
                }
            }
            self.r[rd] = val;
            self.set_flags((val >> 31) & 1 != 0, val == 0, carry, self.flag_v());
        }
        // ---- ADD/SUB reg+imm (00011 op) 0x1800-0x1FFF: 3-operand Rd = Rn (+-) Rm/imm3 ----
        // [10:9]: 00=ADD reg, 01=SUB reg, 10=ADD imm3, 11=SUB imm3
        // [8:6]=Rm/imm3, [5:3]=Rn, [2:0]=Rd  (original Thumb/ARMv4T; Unicorn/QEMU-geprueft)
        else if (hw & 0xF800) == 0x1800 {
            let sub = (hw & 0x0200) != 0; // bit9: SUB
            let imm = (hw & 0x0400) != 0; // bit10: Immediate-Form
            let field = ((hw >> 6) & 7) as usize; // [8:6]: Rm-Nummer oder imm3-Wert
            let rn = ((hw >> 3) & 7) as usize; // [5:3]
            let rd = (hw & 7) as usize; // [2:0]
            let a = self.r[rn];
            let b = if imm { field as u32 } else { self.r[field] };
            let (res, c, v);
            if !sub {
                let t = (a as u64) + (b as u64);
                res = t as u32;
                c = (t >> 32) & 1 != 0;
                v = ((a ^ b) & 0x8000_0000 == 0) && ((a ^ res) & 0x8000_0000 != 0);
            } else {
                res = a.wrapping_sub(b);
                c = a >= b;
                v = ovf_sub(a, b, res);
            }
            self.r[rd] = res;
            self.set_flags((res >> 31) & 1 != 0, res == 0, c, v);
        }
        // ---- 0x4000-0x47FF group ----
        else if op11 == 8 {
            if hw < 0x4400 {
                // misc ops: Rdn = Rdn op Rm (op = bits[9:6]); all set flags.
                let op = (hw >> 6) & 0xF;
                let rm = ((hw >> 3) & 7) as usize;
                let rdn = (hw & 7) as usize;
                let a = self.r[rdn];
                let b = self.r[rm];
                let mut res = a;
                let mut c = self.flag_c();
                let mut v = self.flag_v(); // logical/MUL leave C/V untouched
                match op {
                    0 => res = a & b, // AND (N/Z)
                    1 => res = a ^ b, // EOR (N/Z)
                    2 => {
                        // LSL (by Rm)
                        let n = b & 0xFF;
                        if n == 0 {
                            res = a;
                        } else if n >= 32 {
                            res = 0;
                            c = false;
                        } else {
                            c = (a >> (32 - n)) & 1 != 0;
                            res = a.wrapping_shl(n);
                        }
                    }
                    3 => {
                        // LSR
                        let n = b & 0xFF;
                        if n == 0 {
                            res = a;
                        } else if n >= 32 {
                            res = 0;
                            c = false;
                        } else {
                            c = (a >> (n - 1)) & 1 != 0;
                            res = a.wrapping_shr(n);
                        }
                    }
                    4 => {
                        // ASR
                        let n = b & 0xFF;
                        if n == 0 {
                            res = a;
                        } else if n >= 32 {
                            c = (a >> 31) & 1 != 0;
                            res = if a & 0x8000_0000 != 0 { 0xFFFF_FFFF } else { 0 };
                        } else {
                            c = (a >> (n - 1)) & 1 != 0;
                            res = (a as i32 >> n) as u32;
                        }
                    }
                    5 => {
                        // ADC
                        let t = (a as u64) + (b as u64) + if c { 1 } else { 0 };
                        res = t as u32;
                        c = (t >> 32) & 1 != 0;
                        v = ((a ^ b) & 0x8000_0000 == 0) && ((a ^ res) & 0x8000_0000 != 0);
                    }
                    6 => {
                        // SBC
                        let bb = b.wrapping_add(if c { 0 } else { 1 });
                        let t = (a as u64).wrapping_sub(bb as u64);
                        res = t as u32;
                        c = a >= bb;
                        v = ((a ^ b) & 0x8000_0000 != 0) && ((a ^ res) & 0x8000_0000 != 0);
                    }
                    7 => {
                        // ROR
                        let n = b & 31;
                        if n == 0 {
                            res = a;
                            c = (a >> 31) & 1 != 0;
                        } else {
                            c = (a >> (n - 1)) & 1 != 0;
                            res = a.rotate_right(n);
                        }
                    }
                    8 => res = a & b, // TST (flags-only)
                    9 => {
                        // NEG/RSB
                        res = 0u32.wrapping_sub(b);
                        c = b == 0; // C++: (0u >= b) -- borrow iff b == 0
                        v = ovf_sub(0, b, res);
                    }
                    10 => {
                        // CMP (flags-only)
                        res = a.wrapping_sub(b);
                        c = a >= b;
                        v = ovf_sub(a, b, res);
                    }
                    11 => {
                        // CMN
                        let t = (a as u64) + (b as u64);
                        res = t as u32;
                        c = (t >> 32) & 1 != 0;
                        v = ((a ^ b) & 0x8000_0000 == 0) && ((a ^ res) & 0x8000_0000 != 0);
                    }
                    12 => res = a | b,             // ORR (N/Z)
                    13 => res = a.wrapping_mul(b), // MUL (N/Z only)
                    14 => res = a & !b,            // BIC (N/Z)
                    15 => res = !b,                // MVN (N/Z)
                    _ => {}
                }
                let flag_only = op == 8 || op == 10 || op == 11;
                if !flag_only {
                    self.r[rdn] = res;
                }
                self.set_flags((res >> 31) & 1 != 0, res == 0, c, v);
            } else if (hw >> 8) == 0x44 {
                // ADD (register) T0/T1 -- capstone-verified: Rm = bits[6:3]
                // (0-15), Rd = (bit7 ? 8+bits[2:0] : bits[2:0]). Best-effort
                // (no flag writes; C++/Rust parity, flag behaviour unverified).
                let rm = ((hw >> 3) & 0xF) as usize;
                let rd = (hw & 7) as usize + ((((hw >> 7) & 1) << 3) as usize);
                let b = if rm == 15 { pc_base } else { self.r[rm] };
                self.r[rd] = self.r[rd].wrapping_add(b);
            } else if (hw >> 8) == 0x45 {
                // CMP (register) -- capstone-verified: Rm = bits[6:3] (0-15),
                // Rn = (bit7 ? 8+bits[2:0] : bits[2:0]). Flags only, NO
                // writeback. Was mis-decoded as ADD together with 0x44xx,
                // corrupting Rn every execution -- emibios' word-copy loop
                // (cmp r1, ip = 0x4561) ran away, the boot screen never
                // handed off and the display stayed white.
                let rm = ((hw >> 3) & 0xF) as usize;
                let rn = (hw & 7) as usize + ((((hw >> 7) & 1) << 3) as usize);
                let a = if rn == 15 { pc_base } else { self.r[rn] };
                let b = if rm == 15 { pc_base } else { self.r[rm] };
                let res = a.wrapping_sub(b);
                let c = a >= b;
                let v = ovf_sub(a, b, res);
                self.set_flags((res >> 31) & 1 != 0, res == 0, c, v);
            } else if (hw >> 8) == 0x46 {
                // MOV (register) T2 -- capstone-verified layout: 0100 0110,
                // bit6 selects Rm high (r8-r15), bit7 selects Rd high;
                // Rm = bits[5:3], Rd = bits[2:0]. 0x46C0 (mov r8, r8) is the
                // assembler's flag-preserving nop filler -- emibios TPAD nops
                // hit it; the old 4-bit rm / 3-bit rd decode turned it into
                // "r0 = r8" and zeroed r0 during RegisterRamReset.
                let rm = ((hw >> 3) & 7) as usize + ((((hw >> 6) & 1) << 3) as usize);
                let rd = (hw & 7) as usize + ((((hw >> 7) & 1) << 3) as usize);
                if rd == 15 {
                    // MOV PC, Rm -- BRANCH. target = Rm & ~1, but the T bit
                    // is NOT taken from bit0: ARMv4T Thumb MOV-PC stays in
                    // Thumb state (only BX/BLX/LDR{PC}/POP{PC} switch). The
                    // branch itself matters: the r[15] write used to be
                    // silently dropped (step end overwrites r15 with
                    // next+8), so every epilogue fell through -- GBATEK: a
                    // sub-routine "may 'return' by MOV PC,R14" (standard
                    // THUMB epilogue after `bl`, LR = (addr+4)|1).
                    //
                    // T-switch removal: Castlevania HoD (EU) computes its
                    // scene-dispatch target as index*4 + base -- ALWAYS EVEN
                    // -- then branches via `mov pc, r0` @0x08000530. Taking
                    // T from bit0 flipped to ARM on the even target and
                    // decoded the THUMB bl-stubs (0xF001..) as ARM words ->
                    // runaway through the thunk table @0x0800053C -> black
                    // screen (C++ reference emulator: same, PNG mean=0).
                    // mGBA (only emulator booting the ROM) keeps Thumb:
                    // isa-thumb.c MOV3 -> ThumbWritePC masks r0&~1 with no
                    // mode change. Epilogues stay correct: LR=(addr+4)|1 is
                    // odd, target=(addr+4), already Thumb.
                    let v = if rm == 15 { pc_base } else { self.r[rm] };
                    next = v & !1u32;
                    cost = 2; // branch, same cost class as BX
                } else {
                    // PC as a SOURCE register reads as addr+4 in Thumb
                    // state (r[15] carries the ARM-convention fetch+8).
                    // Crash Bandicoot (ACQP) builds its interworking
                    // return trampoline as `mov r2, pc; adds r2, #5;
                    // mov lr, r2; bx r1` -- without this the trampoline
                    // address is 4 bytes off, the IWRAM callee's
                    // `bx lr` lands past the wrapper's
                    // `add sp, #0x2c` epilogue, `pop {r0}` reads the
                    // parameter block instead of the saved LR, and the
                    // tail `bx r0` jumps into int16 data -> runaway ->
                    // halt right after the first intro screen.
                    let v = if rm == 15 { pc_base } else { self.r[rm] };
                    self.r[rd] = v;
                }
            } else if (hw >> 8) == 0x47 && (hw >> 7) & 1 == 0 {
                // BX: switch instruction set; target = Rm & ~1, T = Rm bit0.
                // PC operand: r[15] follows the ARM-convention fetch+8, but
                // hardware reads PC as addr+4 in Thumb state (= pc_base).
                // `bx pc` (0x4778) is a linker interworking trampoline
                // (Thumb bl -> bx pc -> ARM b veneer -> real body):
                // Castlevania HoD (EU) @0x080c379c branched to r15 = addr+8
                // = 0x080c37a4, skipping the `b 0x080174ac` veneer at
                // 0x080c37a0, slid through a pointer table as ARM (cond=EQ
                // garbage words) until a `pop` loaded a garbage sp at
                // 0x080c38fc -> UNMAP 0x07433f30, LCD never came on
                // (frozen/blank screen). ARMv4T B1.2.2: Thumb PC reads
                // as current address + 4.
                let rm = ((hw >> 3) & 0xF) as usize;
                let rmv = if rm == 15 { pc_base } else { self.r[rm] };
                let target = rmv & !1u32;
                self.thumb = rmv & 1 != 0;
                next = target;
                cost = 2;
            } else if (hw >> 8) == 0x47 && (hw >> 7) & 1 != 0 {
                // BLX (register): link (LR = (addr+2)|1, Thumb return) + switch.
                // Bit0-Konvention (ARMv7/GBATEK): ein in Thumb-State gesetztes LR
                // traegt bit0=1, damit ein spateres BX lr (oder pop{r1};bx r1
                // Trampoline) den Thumb-Zustand wiederherstellt. Gefunden via
                // Crash Bandicoot (ACQP): ohne ihn fiel der Trampoline in ARM.
                let rm = ((hw >> 3) & 0xF) as usize;
                self.r[14] = addr.wrapping_add(2) | 1;
                // PC operand reads addr+4 in Thumb state (see BX arm)
                let rmv = if rm == 15 { pc_base } else { self.r[rm] };
                let target = rmv & !1u32;
                self.thumb = rmv & 1 != 0;
                next = target;
                cost = 2;
            } else {
                cost = 1; // undefined within 0x4000-0x47FF -> NOP
            }
        }
        // ---- LDR literal (PC-relative) (01001): Rt = [PC&~3 + imm8*4] ----
        else if (hw & 0xF800) == 0x4800 {
            let rt = ((hw >> 8) & 7) as usize;
            let imm8 = hw & 0xFF;
            let base = (pc_base & !3u32).wrapping_add(imm8 * 4u32);
            self.r[rt] = bus.read32(base, addr, true);
        }
        // ---- LDR/STR [Rn, Rm] (0101x) ----
        else if op11 == 0xA || op11 == 0xB {
            let rm = ((hw >> 6) & 7) as usize;
            let rn = ((hw >> 3) & 7) as usize;
            let rt = (hw & 7) as usize;
            let base = self.r[rn].wrapping_add(self.r[rm]);
            let op = (hw >> 9) & 7; // bits[11:9] select the transfer
            match op {
                0 => bus.write32(base, self.r[rt], addr), // 0x5000 STR
                1 => bus.write16(base, (self.r[rt] & 0xFFFF) as u16, addr), // 0x5200 STRH
                2 => bus.write8(base, (self.r[rt] & 0xFF) as u8, addr), // 0x5400 STRB
                3 => {
                    // 0x5600 LDRSB
                    let sb = bus.read8(base, addr, true) as i8;
                    self.r[rt] = sb as i32 as u32;
                }
                4 => self.r[rt] = bus.read32(base, addr, true), // 0x5800 LDR
                5 => self.r[rt] = bus.read16(base, addr, true) as u32, // 0x5A00 LDRH
                6 => self.r[rt] = bus.read8(base, addr, true) as u32, // 0x5C00 LDRB
                7 => {
                    // 0x5E00 LDRSH
                    let sh = bus.read16(base, addr, true) as i16;
                    self.r[rt] = sh as i32 as u32;
                }
                _ => {} // unreachable: all 8 op values handled above
            }
            cost = 2;
        }
        // ---- LDR/STR [Rn, #imm5] (op11 12..17; kind=op11>>1: 6 word,7 byte,8 half) ----
        // Offset scale is transfer-width dependent (ARMv4T THUMB, capstone-verified):
        //   word LDR/STR: imm5*4 | byte LDRB/STRB: imm5*1 | half LDRH/STRH: imm5*2.
        // (Earlier code used imm5*4 for ALL widths -> STRH/LDRB/STRB offsets doubled/
        //  quadrupled, misrouting emibios DMA/CNT_H re-arm writes. See boot-screen fix.)
        else if (0xC..=0x11).contains(&op11) {
            let imm5 = (hw >> 6) & 0x1F;
            let rn = ((hw >> 3) & 7) as usize;
            let rt = (hw & 7) as usize;
            let kind = op11 >> 1; // 6=word, 7=byte, 8=half
            let scale = match kind {
                6 => 4u32, // word
                7 => 1u32, // byte
                _ => 2u32, // half
            };
            let base = self.r[rn].wrapping_add(imm5 * scale);
            let is_load = (op11 & 1) != 0;
            if !is_load {
                if kind == 7 {
                    bus.write8(base, (self.r[rt] & 0xFF) as u8, addr);
                } else if kind == 8 {
                    bus.write16(base, (self.r[rt] & 0xFFFF) as u16, addr);
                } else {
                    bus.write32(base, self.r[rt], addr);
                }
            } else {
                let val = if kind == 7 {
                    bus.read8(base, addr, true) as u32
                } else if kind == 8 {
                    bus.read16(base, addr, true) as u32
                } else {
                    bus.read32(base, addr, true)
                };
                self.r[rt] = val;
            }
            cost = 2;
        }
        // ---- LDR/STR [SP, #imm8*4] (10010/10011) ----
        else if (hw & 0xF800) == 0x9000 || (hw & 0xF800) == 0x9800 {
            let rt = ((hw >> 8) & 7) as usize;
            let imm8 = hw & 0xFF;
            let base = self.r[13].wrapping_add(imm8 * 4u32);
            let is_load = (hw & 0x0800) != 0;
            if is_load {
                self.r[rt] = bus.read32(base, addr, true);
            } else {
                bus.write32(base, self.r[rt], addr);
            }
            cost = 2;
        }
        // ---- ADR (op11 = 0x14, 0xA0xx): Rd = Align(PC,4) + imm8*4 ----
        // ARMv4T THUMB ADR T1: PC = addr + 4 (= pc_base); word-aligned base
        // per the ARM semantics ("in Thumb state, ADR can generate
        // word-aligned addresses only"). Root cause of the Zelda Minish Cap
        // runaway: this range used to fall through to the NOP fallback, so
        // `adr r1,#4; bx r1` (IWRAM 0x03004052) kept r1 stale and the bx
        // branched to garbage. The C++ reference has the same gap (legacy).
        else if op11 == 0x14 {
            let rd = ((hw >> 8) & 7) as usize;
            let imm8 = hw & 0xFF;
            self.r[rd] = (pc_base & !3u32).wrapping_add(imm8 << 2);
        }
        // ---- ADD Rd, SP (op11 = 0x15, 0xA8xx): Rd = SP + imm8*4 ----
        // Flags untouched (capstone sweep: 0xa804 -> "add r0, sp, #0x10").
        else if op11 == 0x15 {
            let rd = ((hw >> 8) & 7) as usize;
            let imm8 = hw & 0xFF;
            self.r[rd] = self.r[13].wrapping_add(imm8 << 2);
        }
        // ---- ADD/SUB SP (0xB0xx) + PUSH (0xB4xx/0xB5xx) ----
        else if op11 == 0x16 {
            // 0xB000-0xB7FF
            let hi = (hw >> 8) & 0xFF;
            if hi == 0xB0 {
                // ADD SP (bit7=0) / SUB SP (bit7=1)
                let sub = (hw >> 7) & 1 != 0;
                let imm7 = hw & 0x7F;
                self.r[13] = if sub {
                    self.r[13].wrapping_sub(imm7 * 4u32)
                } else {
                    self.r[13].wrapping_add(imm7 * 4u32)
                };
            } else if hi == 0xB4 || hi == 0xB5 {
                // PUSH {Rlist[, lr]}
                let m = (hw >> 8) & 1 != 0;
                let rlist = hw & 0xFF;
                let mut n = rlist.count_ones();
                if m {
                    n += 1;
                }
                let sp = self.r[13].wrapping_sub(4 * n);
                let mut cur = sp;
                for reg in 0..8u32 {
                    if rlist & (1 << reg) != 0 {
                        bus.write32(cur, self.r[reg as usize], addr);
                        cur = cur.wrapping_add(4);
                    }
                }
                if m {
                    bus.write32(cur, self.r[14], addr);
                    // C++ bumps cur here too but never reads it; dead store dropped.
                }
                self.r[13] = sp;
                cost = 1 + n;
            } else {
                cost = 1; // undefined -> NOP
            }
        }
        // ---- POP (0xBCxx no pc / 0xBDxx with pc): bit8 selects PC ----
        else if op11 == 0x17 {
            // 0xB800-0xBFFF
            let hi = (hw >> 8) & 0xFF;
            if hi != 0xBC && hi != 0xBD {
                cost = 1; // undefined -> NOP
            } else {
                let p = (hw >> 8) & 1 != 0;
                let rlist = hw & 0xFF;
                let n = rlist.count_ones();
                let sp = self.r[13];
                let mut cur = sp;
                let mut pc_val = 0u32;
                let mut pc_in = false;
                for reg in 0..8u32 {
                    if rlist & (1 << reg) != 0 {
                        let v = bus.read32(cur, addr, true);
                        self.r[reg as usize] = v;
                        cur = cur.wrapping_add(4);
                    }
                }
                if p {
                    pc_val = bus.read32(cur, addr, true);
                    // C++ bumps cur here too but never reads it; dead store dropped.
                    pc_in = true;
                }
                self.r[13] = sp.wrapping_add(4 * (n + if p { 1 } else { 0 }));
                if pc_in {
                    // Bit0 convention (ARMv7/GBATEK): a Thumb return address in
                    // LR carries bit0=1. POP{PC} must mask it -- Thumb executes at
                    // even halfword addresses and r[15] is maintained as addr+8, so
                    // an unmasked odd pc_val would make the next fetch land on an
                    // ODD address (misaligned garbage decode -> runaway stores). BX
                    // and MOV PC,Rm already mask bit0. Found via Zelda: The Minish
                    // Cap (EU): epilogue `pop {r4,pc}` @0x8056086 returned to
                    // LR=0x8055f77 -> fetch @odd 0x8055f77 -> garbage writes.
                    next = pc_val & !1u32;
                    cost = 1 + (n + 1);
                } else {
                    cost = 1 + n;
                }
            }
        }
        // ---- STMIA (11000) / LDMIA (11001) ----
        else if op11 == 0x18 || op11 == 0x19 {
            let load = op11 == 0x19;
            let rn = ((hw >> 8) & 0x7) as usize;
            let rlist = hw & 0xFF;
            let mut cur = self.r[rn];
            let n = rlist.count_ones();
            for reg in 0..8u32 {
                if rlist & (1 << reg) != 0 {
                    if load {
                        let v = bus.read32(cur, addr, true);
                        self.r[reg as usize] = v;
                    } else {
                        bus.write32(cur, self.r[reg as usize], addr);
                    }
                    cur = cur.wrapping_add(4);
                }
            }
            self.r[rn] = cur;
            cost = 1 + n;
        }
        // ---- B<cond> / UDF / SWI (1101x) ----
        else if (hw >> 12) == 0xD {
            let cond = (hw >> 8) & 0xF;
            let imm8 = hw & 0xFF;
            if cond == 0xF {
                // SWI / SVC (Thumb: 1101 1111 imm8)
                self.enter_exception(
                    self.vector_base.wrapping_add(0x08),
                    MODE_SVC,
                    false, // setI
                    false, // setF
                    addr.wrapping_add(2),
                );
                exception_taken = true;
                cost = 1;
                // Thumb SWI number = imm8 (bits[7:0]). Routed through
                // Cpu::svc_call (swi.rs); unimplemented numbers stay a no-op.
                // Gated like the ARM path: native service only when no real
                // BIOS is loaded (with --bios the BIOS handler does the work).
                if !bus.has_bios() {
                    self.svc_call(imm8 as u8, bus);
                }
            } else if cond == 0xE {
                // UDF (permanently undefined) -- treat as NOP
                cost = 1;
            } else if self.cond_holds(cond) {
                let off = (imm8 as i8) as i32 * 2; // imm8 sign-extended *2
                next = pc_base.wrapping_add(off as u32);
                cost = 2;
            } else {
                cost = 1;
            }
        }
        // ---- B (unconditional) (11100): imm11 sign-extended, *2 ----
        else if op11 == 0x1C {
            // 0xE000-0xE7FF
            let imm11 = hw & 0x7FF;
            let imm11s = if imm11 & 0x400 != 0 {
                (imm11 as i32).wrapping_sub(0x800)
            } else {
                imm11 as i32
            };
            next = pc_base.wrapping_add((imm11s << 1) as u32);
            cost = 2;
        }
        // ---- BL / BLX-immediate (32-bit, hw1 prefix 11110 = 0xF000..0xF7FF) ----
        // Encodings verified against keystone 0.9.2 + capstone 5.0.7:
        //   hw1:        11110 S imm10            S = bit10, imm10 = bits[9:0]
        //   hw2 (BL):   11111 J1 J2 imm11        hw2 (BLX): 11101 J1 J2 imm11
        //   offset = SignExtend22(imm10<<12 | J1<<11 | J2<<10 | imm11<<1)
        //   target = (hw1addr + 4) + offset;   LR = (hw1addr + 4) | 1.
        // BL stays in Thumb; BLX switches to ARM.
        else if op11 == 0x1E {
            let hw2 = bus.read16(addr.wrapping_add(2), addr, false) as u32; // trace-bypassed
            let imm10 = hw & 0x3FF;
            let j1 = (hw2 >> 10) & 1;
            let j2 = (hw2 >> 9) & 1;
            let raw = (imm10 << 12) | (j1 << 11) | (j2 << 10) | ((hw2 & 0x1FF) << 1);
            let off = if raw & 0x20_0000 != 0 {
                (raw | 0xFFC0_0000) as i32
            } else {
                raw as i32
            };
            let target = addr.wrapping_add(4).wrapping_add(off as u32);
            // LR: next halfword | 1 -- Thumb-State-LR traegt immer bit0=1
            // (ARMv7/GBATEK), damit BX lr nach Thumb zurueckkehrt. Crash
            // Bandicoot (ACQP)-Regression: plain addr+4 liess den pop{r1};bx r1
            // Trampoline in ARM-Mode auf Thumb-Code fallen -> PC=0.
            self.r[14] = addr.wrapping_add(4) | 1;
            if (hw2 & 0xF800) == 0xF800 {
                next = target; // BL (11111): Thumb
            } else if (hw2 & 0xF800) == 0xE800 {
                self.thumb = false; // BLX (11101): ARM
                next = target;
            } else {
                next = addr.wrapping_add(4); // unknown pair: skip
            }
            cost = 2;
        }
        // ---- fallback: unknown -> NOP ----
        else {
            cost = 1;
        }

        if !exception_taken {
            self.r[15] = next.wrapping_add(8);
        }
        self.cycles += cost as u64;
        cost
    }
}

// ---------------- barrel shifter (shared by all data-processing) -----------
/// Shift `val` by `amount` (0..255), type 0=LSL 1=LSR 2=ASR 3=ROR. Produces a
/// carry-out. EDGE CASE ("gboy lesson"): a shift by 0 leaves the carry
/// unchanged -- deliberate, documented, unverified against hardware.
fn barrel_shift(val: u32, ty: u32, amount: u32, carry_in: bool) -> (u32, bool) {
    let a = amount & 0xFF;
    if a == 0 {
        return (val, carry_in);
    }
    match ty {
        0 => {
            // LSL
            if a >= 32 {
                (0, false)
            } else {
                ((val << a), (val >> (32 - a)) & 1 != 0)
            }
        }
        1 => {
            // LSR
            if a >= 32 {
                (0, false)
            } else {
                (val >> a, (val >> (a - 1)) & 1 != 0)
            }
        }
        2 => {
            // ASR
            if a >= 32 {
                (
                    if val & 0x8000_0000 != 0 {
                        0xFFFF_FFFF
                    } else {
                        0
                    },
                    (val >> 31) & 1 != 0,
                )
            } else {
                ((val as i32 >> a) as u32, (val >> (a - 1)) & 1 != 0)
            }
        }
        _ => {
            // ROR
            let n = a & 31;
            if n == 0 {
                (val, (val >> 31) & 1 != 0) // ROR by 32k
            } else {
                (val.rotate_right(n), (val >> (n - 1)) & 1 != 0)
            }
        }
    }
}

fn ror32(v: u32, n: u32) -> u32 {
    v.rotate_right(n & 31) // rotate_right masks internally; n==0 -> v
}

/// Thumb ADD/SUB overflow helper: V = signs of operands differ AND sign of
/// result differs from operand sign.
fn ovf_sub(a: u32, b: u32, res: u32) -> bool {
    ((a ^ b) & 0x8000_0000 != 0) && ((a ^ res) & 0x8000_0000 != 0)
}

// ---------------- data-processing ALU --------------------------------------
/// op = bits[24:21]. Arithmetic ops set carry/overflow; logical/shift ops
/// leave them at carry_in (caller uses the shifter carry instead).
/// Returns (result, carry_out, overflow_out).
fn data_alu(op: u32, op1: u32, op2: u32, carry_in: bool) -> (u32, bool, bool) {
    let mut carry_out = carry_in;
    let mut overflow_out = false;
    let a = op1 as u64;
    let b = op2 as u64;
    let result = match op {
        0b0000 => op1 & op2, // AND
        0b0001 => op1 ^ op2, // EOR
        0b0010 => {
            // SUB
            carry_out = a >= b;
            let r = a.wrapping_sub(b) as u32;
            overflow_out = ((op1 ^ op2) & 0x8000_0000 != 0) && ((op1 ^ r) & 0x8000_0000 != 0);
            r
        }
        0b0011 => {
            // RSB (op2 - op1)
            carry_out = b >= a;
            let r = b.wrapping_sub(a) as u32;
            overflow_out = ((op1 ^ op2) & 0x8000_0000 != 0) && ((op2 ^ r) & 0x8000_0000 != 0);
            r
        }
        0b0100 => {
            // ADD
            let res = a + b;
            carry_out = (res >> 32) & 1 != 0;
            let r = res as u32;
            overflow_out = ((op1 ^ op2) & 0x8000_0000 == 0) && ((op1 ^ r) & 0x8000_0000 != 0);
            r
        }
        0b0101 => {
            // ADC (op1 + op2 + C)
            let res = a + b + if carry_in { 1 } else { 0 };
            carry_out = (res >> 32) & 1 != 0;
            let r = res as u32;
            overflow_out = ((op1 ^ op2) & 0x8000_0000 == 0) && ((op1 ^ r) & 0x8000_0000 != 0);
            r
        }
        0b0110 => {
            // SBC (op1 - op2 - (1-C))
            let bb = b + if carry_in { 0 } else { 1 };
            carry_out = a >= bb;
            let r = a.wrapping_sub(bb) as u32;
            overflow_out = ((op1 ^ op2) & 0x8000_0000 != 0) && ((op1 ^ r) & 0x8000_0000 != 0);
            r
        }
        0b0111 => {
            // RSC (op2 - op1 - (1-C))
            let aa = a + if carry_in { 0 } else { 1 };
            carry_out = b >= aa;
            let r = b.wrapping_sub(aa) as u32;
            overflow_out = ((op1 ^ op2) & 0x8000_0000 != 0) && ((op2 ^ r) & 0x8000_0000 != 0);
            r
        }
        0b1000 => op1 & op2, // TST
        0b1001 => op1 ^ op2, // TEQ
        0b1010 => {
            // CMP (op1 - op2)
            carry_out = a >= b;
            let r = a.wrapping_sub(b) as u32;
            overflow_out = ((op1 ^ op2) & 0x8000_0000 != 0) && ((op1 ^ r) & 0x8000_0000 != 0);
            r
        }
        0b1011 => {
            // CMN (op1 + op2)
            let res = a + b;
            carry_out = (res >> 32) & 1 != 0;
            let r = res as u32;
            overflow_out = ((op1 ^ op2) & 0x8000_0000 == 0) && ((op1 ^ r) & 0x8000_0000 != 0);
            r
        }
        0b1100 => op1 | op2,  // ORR
        0b1101 => op2,        // MOV
        0b1110 => op1 & !op2, // BIC
        0b1111 => !op2,       // MVN
        _ => op2,
    };
    (result, carry_out, overflow_out)
}

/// Decode operand2 (barrel-shifted). I = bit25 (1 = immediate).
/// Returns (op2, shifter_carry).
fn operand2(cpu: &Cpu, w: u32, i: bool) -> (u32, bool) {
    if i {
        let rot = (w >> 8) & 0xF;
        let imm = w & 0xFF;
        // immediate rotate: carry preserved
        (ror32(imm, rot * 2), cpu.flag_c())
    } else {
        let rm = cpu.r[(w & 0xF) as usize];
        let ty = (w >> 5) & 3;
        if (w >> 4) & 1 != 0 {
            // register-specified shift: amount = R[Rs] (bits[11:8])
            let rs = ((w >> 8) & 0xF) as usize;
            let amt = cpu.r[rs];
            barrel_shift(rm, ty, amt, cpu.flag_c())
        } else {
            // immediate shift: amount = bits[11:7] (imm5). ARM DecodeImmShift
            // (DDI0406C A8.4.3): an imm5 of 0 encodes a shift of 32 for LSR and
            // ASR -- only LSL treats 0 as "no shift" (ROR#0 is a no-op). Without
            // this, emibios's `mov r12, r0, asr #32` sign-mask idiom (encoded
            // imm5=0) decoded as a no-op and corrupted the divide-by-zero path
            // (|Number| computed wrong -> spurious .div_freeze park under --bios).
            let amt = (w >> 7) & 0x1F;
            let amt = if amt == 0 && (ty == 1 || ty == 2) {
                32
            } else {
                amt
            };
            barrel_shift(rm, ty, amt, cpu.flag_c())
        }
    }
}

// ---------------- C-strtol emulation (GBA_BOOT_MODE, base 0) ----------------
/// Mimic C strtol(s, NULL, 0): optional sign, optional 0x/0X (hex) or leading
/// 0 (octal) prefix. Returns None on parse failure.
fn parse_c_long(s: &str) -> Option<i64> {
    let t = s.trim();
    let (neg, t) = if let Some(rest) = t.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = t.strip_prefix('+') {
        (false, rest)
    } else {
        (false, t)
    };
    let (radix, digits) = if let Some(rest) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"))
    {
        (16, rest)
    } else if t.len() > 1 && t.starts_with('0') {
        (8, &t[1..])
    } else {
        (10, t)
    };
    let v = i64::from_str_radix(digits, radix).ok()?;
    Some(if neg { -v } else { v })
}

/// GBA_IRQ_DEBUG gate for the halt-mode trace (OnceLock = the C++ `static int
/// dbg2 = -1` lazy init, thread-safe).
fn halt_debug() -> bool {
    use std::sync::OnceLock;
    static DBG: OnceLock<bool> = OnceLock::new();
    *DBG.get_or_init(|| {
        std::env::var("GBA_IRQ_DEBUG")
            .map(|v| !v.is_empty())
            .unwrap_or(false)
    })
}

// ---------------------------------------------------------------------------
// Savestate (Step 12 / Phase 5): GBASTATE payload -- field order 1:1 the C++
// `Cpu::saveState`/`loadState` member implementations (savestate.cpp).
// ---------------------------------------------------------------------------
impl Cpu {
    pub fn save_state(&self, w: &mut crate::savestate::Writer) {
        for &v in self.r.iter() {
            w.u32(v);
        }
        w.u32(self.cpsr);
        w.u8(self.thumb as u8);
        w.u64(self.cycles);
        for &v in self.spsr_bank.iter() {
            w.u32(v);
        }
        for &v in self.r14_bank.iter() {
            w.u32(v);
        }
        for &v in self.sp_bank.iter() {
            w.u32(v); // Step 14b: per-mode SP bank
        }
        w.u8((self.ime as u8) | ((self.ei_pending as u8) << 1) | ((self.halted as u8) << 2));
        w.u32(self.vector_base);
    }

    pub fn load_state(&mut self, r: &mut crate::savestate::Reader) -> bool {
        for slot in self.r.iter_mut() {
            *slot = r.u32();
        }
        self.cpsr = r.u32();
        self.thumb = r.u8() & 1 != 0;
        self.cycles = r.u64();
        for slot in self.spsr_bank.iter_mut() {
            *slot = r.u32();
        }
        for slot in self.r14_bank.iter_mut() {
            *slot = r.u32();
        }
        for slot in self.sp_bank.iter_mut() {
            *slot = r.u32(); // Step 14b
        }
        let f = r.u8();
        self.ime = f & 1 != 0;
        self.ei_pending = f & 2 != 0;
        self.halted = f & 4 != 0;
        self.vector_base = r.u32();
        r.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_seeds_boot_state() {
        let mut cpu = Cpu::new();
        cpu.reset(0x0800_0000);
        assert_eq!(cpu.r[15], 0x0800_0008);
        assert_eq!(cpu.r[13], 0x0300_7F00);
        assert_eq!(cpu.mode(), MODE_USR);
        assert!(cpu.cpsr & 0xC0 != 0); // IRQ/FIQ masked
        assert!(!cpu.ime && !cpu.ei_pending && !cpu.halted);
        assert!(cpu.sp_bank.iter().all(|&s| s == 0x0300_7FE0));
        assert_eq!(cpu.cycles, 0);
    }

    #[test]
    fn bank_idx_mapping() {
        assert_eq!(Cpu::bank_idx(MODE_USR), 0);
        assert_eq!(Cpu::bank_idx(MODE_FIQ), 1);
        assert_eq!(Cpu::bank_idx(MODE_IRQ), 2);
        assert_eq!(Cpu::bank_idx(MODE_SVC), 3);
        assert_eq!(Cpu::bank_idx(MODE_ABT), 4);
        assert_eq!(Cpu::bank_idx(MODE_UND), 5);
        assert_eq!(Cpu::bank_idx(0x00), 0); // unknown -> slot 0
    }

    #[test]
    fn cond_codes() {
        let mut cpu = Cpu::new();
        cpu.cpsr = 0; // all flags clear
        assert!(!cpu.cond_holds(0b0000)); // EQ: z
        assert!(cpu.cond_holds(0b0001)); // NE: !z
        assert!(cpu.cond_holds(0b1110)); // AL always holds
        assert!(cpu.cond_holds(0b1111)); // NV treated AL
        cpu.set_flags(true, false, false, true);
        assert!(cpu.cond_holds(0b0100)); // MI: n
        assert!(cpu.cond_holds(0b1010)); // VS: n==v
        assert!(!cpu.cond_holds(0b1011)); // VC
    }

    #[test]
    fn parse_c_long_base0() {
        assert_eq!(parse_c_long("19"), Some(19));
        assert_eq!(parse_c_long("0x13"), Some(19));
        assert_eq!(parse_c_long("0X1F"), Some(31));
        assert_eq!(parse_c_long("025"), Some(21)); // octal
        assert_eq!(parse_c_long("-3"), Some(-3));
        assert_eq!(parse_c_long("  7 "), Some(7));
        assert_eq!(parse_c_long("garbage"), None);
    }

    #[test]
    fn data_alu_basics() {
        // ADD carry
        let (r, c, _) = data_alu(0b0100, 0xFFFF_FFFF, 1, false);
        assert_eq!(r, 0);
        assert!(c);
        // SUB borrow
        let (r, c, _) = data_alu(0b0010, 1, 2, true);
        assert_eq!(r, 0xFFFF_FFFF);
        assert!(!c);
        // MVN
        let (r, ..) = data_alu(0b1111, 0, 0xABCD, false);
        assert_eq!(r, !0xABCD);
    }

    #[test]
    fn barrel_shift_zero_keeps_carry() {
        let (v, c) = barrel_shift(0x8000_0001, 0, 0, true);
        assert_eq!(v, 0x8000_0001);
        assert!(c); // gboy lesson: shift by 0 leaves carry unchanged
        let (v, c) = barrel_shift(0x8000_0000, 2, 32, false);
        assert_eq!(v, 0xFFFF_FFFF); // ASR >= 32
        assert!(c);
    }

    #[test]
    fn operand2_imm5_zero_is_shift_by_32() {
        // ARM DecodeImmShift (DDI0406C A8.4.3): an imm5 of 0 encodes a shift of
        // 32 for LSR and ASR -- only LSL treats 0 as "no shift". emibios's divide
        // sign-mask idiom `mov r12, r0, asr #32` (word 0xe1a0c040) relies on this;
        // decoding it as a no-op corrupted |Number| in the divide-by-zero path and
        // spuriously froze the CPU under --bios (Div(Number>0, 0) -> .div_freeze).
        let mut cpu = Cpu::new();

        // ASR #32 (0xe1a0c040). Positive operand distinguishes fix from no-op bug:
        // no-op would leave 5, the correct shift-by-32 yields the sign mask 0.
        cpu.r[0] = 5;
        let (op2, carry) = operand2(&cpu, 0xe1a0c040, false);
        assert_eq!(op2, 0, "ASR #32 of a positive must be 0, not a no-op");
        assert!(!carry);
        cpu.r[0] = 0xFFFF_FFFF; // -1 -> sign mask, carry = Rm[31]
        let (op2, carry) = operand2(&cpu, 0xe1a0c040, false);
        assert_eq!(op2, 0xFFFF_FFFF);
        assert!(carry);

        // LSR #32 (type=LSR, imm5=0 -> 0xe1a0c020): always 0, never a no-op.
        cpu.r[0] = 0x8000_0001;
        let (op2, _) = operand2(&cpu, 0xe1a0c020, false);
        assert_eq!(op2, 0, "LSR #32 must be 0, not a no-op");

        // LSL #0 (type=LSL, imm5=0 -> 0xe1a0c000) is a genuine no-op, carry kept.
        cpu.r[0] = 0xABCD;
        cpu.set_flags(false, false, true, false); // C = 1
        let (op2, carry) = operand2(&cpu, 0xe1a0c000, false);
        assert_eq!(op2, 0xABCD, "LSL #0 stays a no-op");
        assert!(carry, "LSL #0 preserves carry");
    }

    #[test]
    fn eors_shifted_register_takes_shifter_carry() {
        // mGBA isa-arm.c _neutralS: logical S-ops (AND/EOR/ORR/BIC/MVN/TST/TEQ)
        // take C from the shifter carry, NOT the stale ALU carry_in. emibios's
        // divide-by-zero epilogue `eors r1, r0, r12, asr #32` + `adc r1, r1, #0`
        // relies on this; the old carry routing kept carry_in and produced
        // off-by-one quotients under --bios (Div sweep 243/361, zero/overflow +1).
        // EORS r1, r0, r2, ASR #32  (cond=AL, op=EOR, S=1, Rn=0, Rd=1, Rm=2, ASR imm5=0)
        let w = 0xE030_1042u32;
        let mut next = 0u32;

        // Negative r2 (sign=1): shifter carry must be 1 even though C started 0.
        let mut cpu = Cpu::new();
        cpu.set_flags(false, false, false, false); // C = 0
        cpu.r[0] = 0;
        cpu.r[2] = 0x8000_0000; // sign bit set
        let _ = cpu.data_processing(w, &mut next);
        assert!(
            cpu.flag_c(),
            "EORS with ASR#32 of a negative must set C from the shifter (sign bit)"
        );

        // Positive r2 (sign=0): shifter carry must be 0 even though C started 1.
        let mut cpu = Cpu::new();
        cpu.set_flags(false, false, true, false); // C = 1 (stale)
        cpu.r[0] = 0;
        cpu.r[2] = 0x4000_0000; // sign bit clear
        let _ = cpu.data_processing(w, &mut next);
        assert!(
            !cpu.flag_c(),
            "EORS with ASR#32 of a positive must clear C (shifter carry), not keep the stale 1"
        );

        // Arithmetic ops must still take C from the ALU: ADDS r1, r0, r2 (op=ADD)
        // with a carry-out. Encoding ADDS r1, r0, r2 = 0xE0901002.
        let mut cpu = Cpu::new();
        cpu.set_flags(false, false, false, false);
        cpu.r[0] = 0xFFFF_FFFF;
        cpu.r[2] = 1; // 0xFFFFFFFF + 1 = 0x00000000, carry-out = 1
        let addw = 0xE090_1002u32; // ADDS r1, r0, r2
        let _ = cpu.data_processing(addw, &mut next);
        assert!(cpu.flag_c(), "ADDS carry-out must still come from the ALU");
    }

    #[test]
    fn svc_div_divide_by_zero_pins() {
        // emibios div.s `.div_q01` pins (retail-compatible): Divisor == 0 with
        // |Number| <= 1 returns (r0 = sign-applied 1, r1 = Number, r3 = 1).
        // SWITESTS Div zero[]: div(0,0)=(1,0,1), div(1,0)=(1,1,1), div(-1,0)=(-1,-1,1).
        let cases: [(i32, u32, u32, u32); 3] = [
            (0, 1, 0, 1),
            (1, 1, 1, 1),
            (-1, 0xFFFF_FFFF, 0xFFFF_FFFF, 1),
        ];
        for (num, er0, er1, er3) in cases {
            let mut cpu = Cpu::new();
            cpu.r[0] = num as u32;
            cpu.r[1] = 0; // divisor = 0
            cpu.svc_div();
            assert_eq!(cpu.r[0], er0, "div({num},0) r0");
            assert_eq!(cpu.r[1], er1, "div({num},0) r1");
            assert_eq!(cpu.r[3], er3, "div({num},0) r3");
        }
        // |Number| >= 2 with Divisor == 0: documented deviation (registers
        // unchanged; retail would hang). Must not panic and must not corrupt.
        let mut cpu = Cpu::new();
        cpu.r[0] = 5;
        cpu.r[1] = 0;
        cpu.r[3] = 0xDEAD_BEEF;
        cpu.svc_div();
        assert_eq!(cpu.r[3], 0xDEAD_BEEF, "|Number|>=2 leaves registers unchanged");
    }
    // ---- THUMB ADR / ADD Rd,SP (Zelda Minish Cap runaway root cause) ----

    /// Minimal BIOS-less bus: byte map, enough for instruction fetch + writes.
    struct TestBus {
        mem: std::collections::HashMap<u32, u8>,
    }

    impl TestBus {
        fn new() -> Self {
            Self {
                mem: std::collections::HashMap::new(),
            }
        }
        fn put16(&mut self, addr: u32, hw: u16) {
            self.mem.insert(addr, (hw & 0xFF) as u8);
            self.mem.insert(addr.wrapping_add(1), (hw >> 8) as u8);
        }
    }

    impl MemBus for TestBus {
        fn read32(&mut self, addr: u32, _pc: u32, _trace: bool) -> u32 {
            let mut v = 0u32;
            for i in 0..4u32 {
                v |= (self.mem.get(&addr.wrapping_add(i)).copied().unwrap_or(0) as u32) << (8 * i);
            }
            v
        }
        fn read16(&mut self, addr: u32, _pc: u32, _trace: bool) -> u16 {
            let lo = self.mem.get(&addr).copied().unwrap_or(0) as u16;
            let hi = self.mem.get(&addr.wrapping_add(1)).copied().unwrap_or(0) as u16;
            lo | (hi << 8)
        }
        fn read8(&mut self, addr: u32, _pc: u32, _trace: bool) -> u8 {
            self.mem.get(&addr).copied().unwrap_or(0)
        }
        fn write32(&mut self, addr: u32, val: u32, _pc: u32) {
            for i in 0..4u32 {
                self.mem.insert(addr.wrapping_add(i), (val >> (8 * i)) as u8);
            }
        }
        fn write16(&mut self, addr: u32, val: u16, _pc: u32) {
            self.mem.insert(addr, (val & 0xFF) as u8);
            self.mem.insert(addr.wrapping_add(1), (val >> 8) as u8);
        }
        fn write8(&mut self, addr: u32, val: u8, _pc: u32) {
            self.mem.insert(addr, val);
        }
        fn raise_irq(&mut self, _mask: u16) {}
        fn consume_halt(&mut self) -> bool {
            false
        }
    }

    /// step_thumb PC model: r[15] == addr + 8.
    fn thumb_pc(cpu: &mut Cpu, addr: u32) {
        cpu.r[15] = addr.wrapping_add(8);
    }

    #[test]
    fn thumb_adr_align_pc_plus_imm() {
        // ARMv4T THUMB ADR T1: Rd = Align(PC, 4) + (imm8 << 2), PC = addr + 4
        // (ISA reference pseudocode; ARM SDT: Thumb ADR generates word-aligned
        // addresses only). Goldens are spec-derived, never decoder-derived.
        //
        // Golden 1 -- the exact Zelda Minish Cap word at IWRAM 0x03004052
        // (`adr r1, #4`, hw 0xA101): Align(0x03004056, 4) + 4 = 0x03004058.
        // Before the fix this range fell through to the NOP fallback, r1 kept
        // its stale value and the following `bx r1` branched to garbage.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0300_4052, 0xA101); // adr r1, #4
        thumb_pc(&mut cpu, 0x0300_4052);
        cpu.r[1] = 0xDEAD_BEEF; // stale value must be overwritten
        let cost = cpu.step_thumb(&mut bus);
        assert_eq!(cost, 1);
        assert_eq!(cpu.r[1], 0x0300_4058);

        // Golden 2 -- imm8 = 0xFF (+1020), PC base already 4-aligned.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0800_0000, 0xA7FF); // adr r7, #0x3fc
        thumb_pc(&mut cpu, 0x0800_0000);
        cpu.step_thumb(&mut bus);
        assert_eq!(cpu.r[7], 0x0800_0400); // 0x08000004 + 1020

        // Golden 3 -- unaligned PC base rounds DOWN: Align(0x03004052, 4).
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0300_404E, 0xA400); // adr r4, #0
        thumb_pc(&mut cpu, 0x0300_404E);
        cpu.step_thumb(&mut bus);
        assert_eq!(cpu.r[4], 0x0300_4050);
    }

    #[test]
    fn thumb_bx_pc_uses_thumb_pc_read() {
        // ARMv4T: in Thumb state the PC operand reads as addr + 4 (pc_base)
        // while r[15] keeps the ARM-convention fetch+8. `bx pc` (0x4778) is
        // the interworking trampoline of Castlevania HoD (EU) @0x080c379c:
        // pre-fix it branched to r15 = addr+8 = 0x080c37a4, skipping the
        // ARM `b 0x080174ac` veneer at 0x080c37a0, slid through the pointer
        // table as ARM and halted on a garbage `pop` (frozen screen).
        // Goldens spec-derived (ARMv4T B1.2.2: Thumb PC = addr + 4), never
        // decoder-derived.
        //
        // Golden 1 -- the exact Castlevania word: even addr+4 -> T = 0 ->
        // ARM state; next = addr+4 (NOT the buggy addr+8).
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x080c_379c, 0x4778); // bx pc
        thumb_pc(&mut cpu, 0x080c_379c); // r[15] = addr + 8 (step_thumb model)
        let cost = cpu.step_thumb(&mut bus);
        assert_eq!(cost, 2);
        assert!(!cpu.thumb, "T = (addr+4) & 1 = 0 -> ARM");
        assert_eq!(cpu.r[15], 0x080c_37a0 + 8); // next = addr + 4

        // Golden 2 -- odd addr+4: T = 1 -> stays Thumb, target masked.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0800_0001, 0x4778); // bx pc at odd address
        thumb_pc(&mut cpu, 0x0800_0001);
        cpu.step_thumb(&mut bus);
        assert!(cpu.thumb, "T = (addr+4) & 1 = 1 -> Thumb");
        assert_eq!(cpu.r[15], 0x0800_0004 + 8); // next = (addr+4) & ~1

        // Golden 3 -- bx r3 (non-PC operand) reads r[3] raw, unaffected.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0800_0000, 0x4718); // bx r3
        thumb_pc(&mut cpu, 0x0800_0000);
        cpu.r[3] = 0x0200_0001; // IWRAM target, Thumb bit set
        cpu.step_thumb(&mut bus);
        assert!(cpu.thumb);
        assert_eq!(cpu.r[15], 0x0200_0000 + 8);
    }

    #[test]
    fn thumb_mov_pc_stays_in_thumb_state() {
        // ARMv4T Thumb `MOV PC, Rm` (0x46xx, rd=15) branches to Rm & ~1 but
        // does NOT take the T bit from bit0 -- state switching happens only
        // via BX/BLX/LDR{PC}/POP{PC}. Goldens: ARMv4T Thumb MOV (register)
        // semantics, corroborated independently by mGBA (isa-thumb.c MOV3 ->
        // ThumbWritePC masks r0 & ~1 with no mode change) -- the only
        // emulator booting Castlevania HoD (EU), whose scene dispatch
        // 0x08000530 `mov pc, r0` targets an ALWAYS-EVEN table address.
        // Pre-fix (T = bit0): even target flipped to ARM, the THUMB bl-stubs
        // (0xF001..) decoded as ARM words -> runaway -> black screen.
        //
        // Golden 1 -- the exact Castlevania word 0x4687 (mov pc, r0) with an
        // EVEN r0: stays Thumb (pre-fix: !cpu.thumb -> ARM runaway).
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0800_0530, 0x4687); // mov pc, r0
        thumb_pc(&mut cpu, 0x0800_0530);
        cpu.thumb = true; // Thumb state (helper only seeds r[15])
        cpu.r[0] = 0x0800_05ce; // even dispatch target
        let cost = cpu.step_thumb(&mut bus);
        assert_eq!(cost, 2);
        assert!(cpu.thumb, "Thumb MOV-PC must NOT switch to ARM on even target");
        assert_eq!(cpu.r[15], 0x0800_05ce + 8); // next = r0 & ~1

        // Golden 2 -- standard THUMB epilogue `mov pc, lr` (0x46F7, rm=r14):
        // LR = (addr+4)|1 (odd) -> target = addr+4, stays Thumb. Removing
        // the T-switch must not break returns.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0800_1000, 0x46f7); // mov pc, r14
        thumb_pc(&mut cpu, 0x0800_1000);
        cpu.thumb = true;
        cpu.r[14] = 0x0800_1005; // LR from `bl` = (addr+4)|1
        cpu.step_thumb(&mut bus);
        assert!(cpu.thumb, "epilogue stays Thumb");
        assert_eq!(cpu.r[15], 0x0800_1004 + 8); // next = lr & ~1

        // Golden 3 -- ODD r0: target masked, still Thumb (no state change
        // either way; pins the & ~1 masking).
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0800_0000, 0x4687);
        thumb_pc(&mut cpu, 0x0800_0000);
        cpu.thumb = true;
        cpu.r[0] = 0x0800_05cf; // odd
        cpu.step_thumb(&mut bus);
        assert!(cpu.thumb);
        assert_eq!(cpu.r[15], 0x0800_05ce + 8);
    }

    #[test]
    fn msr_spsr_fc_restores_t_bit() {
        // ARM ARM field specifiers for MSR: c = bits[7:0], x = bits[15:8],
        // s = bits[23:16], f = bits[31:24] (flags, incl. the T bit at 24).
        // Castlevania HoD's IRQ trampoline (IWRAM 0x03003ca0) restores the
        // interrupted CPSR with `msr spsr_fc, r0`; dropping bit 24 resumes
        // Thumb code in ARM state -> garbage BL -> runaway. Pre-fix the f
        // and s masks were swapped, so the T bit never landed.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        cpu.set_mode(MODE_IRQ); // bank_idx 2
        cpu.cpsr |= 0xC0; // I+F set, as in IRQ mode
        cpu.spsr_bank[2] = 0x2000_001F; // clobbered by a nested IRQ (T=0)
        cpu.r[15] = 0x0300_3CA0 + 8;
        cpu.r[0] = 0x2100_001F; // saved CPSR: C flag + T bit + SYS mode
        bus.write32(0x0300_3CA0, 0xE16A_F000, 0x0300_3CA0); // msr spsr_fc, r0
        cpu.step_arm(&mut bus);
        assert_eq!(
            cpu.spsr_bank[2], 0x2100_001F,
            "msr spsr_fc must restore the T bit (bit 24) from Rm"
        );

        // s field alone writes bits[23:16] only, flags untouched.
        cpu.spsr_bank[2] = 0x2100_001F;
        cpu.r[15] = 0x0300_3CA4 + 8;
        cpu.r[0] = 0x00FF_0000;
        bus.write32(0x0300_3CA4, 0xE164_F000, 0x0300_3CA4); // msr spsr_s, r0
        cpu.step_arm(&mut bus);
        assert_eq!(cpu.spsr_bank[2], 0x21FF_001F, "msr spsr_s writes bits[23:16] only");
    }

    #[test]
    fn thumb_strh_reg_offset_bios_cpuset() {
        // BIOS CpuSet halfword copy loop (emibios 0x35a/0x35c, Capstone-verified):
        //   ldrh r3, [r0, r5]  (0x5B43)
        //   strh r3, [r1, r5]  (0x534B)
        // The STRH register-offset form (op=1 in the 0x5000-0x5FFF table) was
        // missing from step_thumb and fell into the `_ => {}` NOP, so the
        // BIOS copied nothing: FROM/WORK palette buffers stayed zero and
        // FireRed booted to a black screen. Golden = exact BIOS word.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0000_035c, 0x534B); // strh r3, [r1, r5]
        thumb_pc(&mut cpu, 0x0000_035c);
        cpu.r[1] = 0x0203_71f8; // FROM buffer base (FireRed title palette)
        cpu.r[5] = 0x2;         // halfword offset -> 0x020371fa
        cpu.r[3] = 0x1234_5678; // only low 16 bits stored
        let cost = cpu.step_thumb(&mut bus);
        assert_eq!(cost, 2);
        assert_eq!(bus.read16(0x0203_71fa, 0x35c, true), 0x5678);

        // Odd offset lands on the unaligned halfword address.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0000_035c, 0x534B);
        thumb_pc(&mut cpu, 0x0000_035c);
        cpu.r[1] = 0x0203_71f8;
        cpu.r[5] = 0x4;
        cpu.r[3] = 0x24A3;
        cpu.step_thumb(&mut bus);
        assert_eq!(bus.read16(0x0203_71fc, 0x35c, true), 0x24A3);

        // Round-trip through LDRH register-offset (0x5B4A: ldrh r2, [r1, r5]).
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0000_035a, 0x5B4A);
        thumb_pc(&mut cpu, 0x0000_035a);
        cpu.r[1] = 0x0203_71f8;
        cpu.r[5] = 0x2;
        bus.write16(0x0203_71fa, 0x24A3, 0x35a);
        cpu.step_thumb(&mut bus);
        assert_eq!(cpu.r[2], 0x24A3);
    }

    #[test]
    fn thumb_add_rd_sp_leaves_flags() {
        // ADD (SP plus immediate) T2, 0xA8xx: Rd = SP + imm8*4, flags UNTOUCHED
        // (capstone sweep: 0xa804 -> "add r0, sp, #0x10", no 's').
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0200_0000, 0xA804); // add r0, sp, #0x10
        thumb_pc(&mut cpu, 0x0200_0000);
        cpu.r[13] = 0x0300_7F00;
        cpu.cpsr = 0xF000_0000; // N|Z|C|V set
        let cost = cpu.step_thumb(&mut bus);
        assert_eq!(cost, 1);
        assert_eq!(cpu.r[0], 0x0300_7F10);
        assert_eq!(cpu.cpsr, 0xF000_0000, "ADD Rd,SP must not touch flags");

        // Max immediate, Rd=7: 0xAFFF (bits[10:8]=111) -> r7 = SP + 1020.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0200_0002, 0xAFFF); // add r7, sp, #0x3fc
        thumb_pc(&mut cpu, 0x0200_0002);
        cpu.r[13] = 0x0300_7F00;
        cpu.step_thumb(&mut bus);
        assert_eq!(cpu.r[7], 0x0300_82FC);
    }

    #[test]
    fn thumb_data_proc_pc_source_addr_plus_4() {
        // ARMv4T: in Thumb state a data-processing instruction that reads PC
        // (r15) as a SOURCE register sees addr+4 -- the emulator's r[15]
        // carries the ARM-convention fetch+8, so pc_base = r[15]-4 is the
        // real Thumb PC. BX/BLX (0x47xx) already converted; MOV (register)
        // (0x46xx), ADD (register) (0x44xx) and CMP (register) (0x45xx) now
        // convert too.
        //
        // Found via Crash Bandicoot (ACQP): the cart wrapper @0x0803a278
        // builds its interworking return trampoline as
        //   mov r2, pc; adds r2, #5; mov lr, r2; bx r1
        // and the IWRAM blend routine returns via `bx lr`. Without the
        // conversion the trampoline address is 4 bytes too high, the return
        // skips the wrapper's `add sp, #0x2c` epilogue, `pop {r0}` reads the
        // stack parameter block (0x2c0, 0x030018b4) instead of the saved
        // registers, and the tail `bx r0` jumps into int16 blend data ->
        // runaway -> halt right after the first intro screen.

        // Golden 1 -- the exact Crash word: `mov r2, pc` (0x467a) at
        // 0x0803a2b0 must yield r2 = 0x0803a2b4 (addr+4), NOT 0x0803a2b8.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0803_a2b0, 0x467a); // mov r2, pc
        thumb_pc(&mut cpu, 0x0803_a2b0); // r[15] = addr + 8 (model)
        cpu.thumb = true;
        cpu.step_thumb(&mut bus);
        assert_eq!(cpu.r[2], 0x0803_a2b4, "mov r2, pc reads addr+4, not addr+8");

        // Golden 2 -- the full Crash trampoline chain (integration):
        // ldr r1,[pc,#8] -> stub; mov r2,pc; adds r2,#5; mov lr,r2; bx r1;
        // stub: bx lr. The trampoline (mov-addr+4+5) & ~1 = 0x0800100A makes
        // the stub's `bx lr` land on 0x0800100A (Thumb), NOT 0x0800100E
        // (pre-fix: mov r2,pc read addr+8 -> 0x0800100F & ~1 = 0x0800100E).
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0800_1000, 0x4902); // ldr r1, [pc, #8] -> 0x0800100C
        bus.put16(0x0800_100C, 0x3001); // literal lo: stub 0x08003001 (odd)
        bus.put16(0x0800_100E, 0x0800); // literal hi
        bus.put16(0x0800_1002, 0x467a); // mov r2, pc
        bus.put16(0x0800_1004, 0x3205); // adds r2, #5
        bus.put16(0x0800_1006, 0x4696); // mov lr, r2
        bus.put16(0x0800_1008, 0x4708); // bx r1
        bus.put16(0x0800_3000, 0x4770); // stub: bx lr
        thumb_pc(&mut cpu, 0x0800_1000);
        cpu.thumb = true;
        for _ in 0..6 {
            cpu.step_thumb(&mut bus);
        }
        assert!(cpu.thumb, "trampoline return stays Thumb");
        assert_eq!(cpu.r[15], 0x0800_100A + 8, "bx lr lands on trampoline addr+4");

        // Golden 3 -- ADD (register) with PC source: `add r3, r3, pc`
        // (0x447b) at 0x08002000, r3 = 0x100 -> 0x100 + 0x08002004.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0800_2000, 0x447b); // add r3, r3, pc
        thumb_pc(&mut cpu, 0x0800_2000);
        cpu.thumb = true;
        cpu.r[3] = 0x100;
        cpu.step_thumb(&mut bus);
        assert_eq!(cpu.r[3], 0x100 + 0x0800_2004);

        // Golden 4 -- CMP (register) with PC source: `cmp r5, pc` (0x457d)
        // at 0x08002002 with r5 = 0x08002006 (== addr+4) -> Z=1, C=1.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0800_2002, 0x457d); // cmp r5, pc
        thumb_pc(&mut cpu, 0x0800_2002);
        cpu.thumb = true;
        cpu.r[5] = 0x0800_2006;
        cpu.cpsr = 0;
        cpu.step_thumb(&mut bus);
        assert_eq!(cpu.cpsr, 0x6000_0000, "Z=1 C=1 (res == 0, a >= b)");

        // Golden 5 -- `mov pc, pc` (0x46ff) at 0x08004000 branches to
        // addr+4 = 0x08004004 (masked & ~1), staying Thumb.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.put16(0x0800_4000, 0x46ff); // mov pc, pc
        thumb_pc(&mut cpu, 0x0800_4000);
        cpu.thumb = true;
        let cost = cpu.step_thumb(&mut bus);
        assert_eq!(cost, 2);
        assert!(cpu.thumb);
        assert_eq!(cpu.r[15], 0x0800_4004 + 8);
    }

    #[test]
    fn arm_single_transfer_register_offset_writeback() {
        // ARMv4T single transfer, register offset with W (bit 21): Rn := accessed
        // address. Gold: mGBA decoder-arm.c block -7A- (STR,P,U,W) decodes as
        // PRE_INCREMENT|WRITEBACK (isa: NAMEPUW). The emibios test_rom addCase()
        // sequence `str r0, [r6, r5, lsl #2]!` + `strb r0, [r6, #0x10]` +
        // `stmib r6!, {r1,r2,r3}` relies on this writeback; before the fix Rn
        // kept its base value and every case record overwrote record 0 (the
        // SWITESTS state corruption seen in test_rom.gba runs).
        //
        // Golden 1 -- the exact test_rom word: STR r0, [r6, r5, LSL #2]!
        // (0xE7A60105, block -7A-). r6 = base, r5 = 3 -> addr = base + 12.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE7A6_0105, 0);
        cpu.r[15] = 0x0800_0000 + 8; // step_arm: addr = r[15] - 8
        cpu.r[6] = 0x0200_0000;
        cpu.r[5] = 3;
        cpu.r[0] = 0x1234_5678;
        let cost = cpu.step_arm(&mut bus);
        assert_eq!(cost, 2);
        assert_eq!(bus.read32(0x0200_000C, 0, false), 0x1234_5678, "store at r6 + (r5<<2)");
        assert_eq!(cpu.r[6], 0x0200_000C, "writeback: Rn := accessed address");

        // Golden 2 -- same form without W (0xE7860105, block -78-): store lands,
        // Rn unchanged. Distinguishes the fix from a blanket writeback.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE786_0105, 0);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[6] = 0x0200_0000;
        cpu.r[5] = 3;
        cpu.r[0] = 0xAAAA_BBBB;
        cpu.step_arm(&mut bus);
        assert_eq!(bus.read32(0x0200_000C, 0, false), 0xAAAA_BBBB);
        assert_eq!(cpu.r[6], 0x0200_0000, "W=0: Rn unchanged");

        // Golden 3 -- load form: LDR r0, [r6, r5, LSL #2]! (0xE7B60105, block
        // -7B-): value loaded, Rn written back.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE7B6_0105, 0);
        bus.write32(0x0200_0010, 0xCAFE_F00D, 0);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[6] = 0x0200_0000;
        cpu.r[5] = 4;
        cpu.r[0] = 0;
        cpu.step_arm(&mut bus);
        assert_eq!(cpu.r[0], 0xCAFE_F00D, "load from r6 + (r5<<2)");
        assert_eq!(cpu.r[6], 0x0200_0010, "writeback: Rn := accessed address");

        // Golden 4 -- U=0 subtract + W (0xE7260105, block -72-): addr = r6 - (r5<<2).
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE726_0105, 0);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[6] = 0x0200_0040;
        cpu.r[5] = 4;
        cpu.r[0] = 0x7777_7777;
        cpu.step_arm(&mut bus);
        assert_eq!(bus.read32(0x0200_0030, 0, false), 0x7777_7777, "store at r6 - (r5<<2)");
        assert_eq!(cpu.r[6], 0x0200_0030, "writeback: Rn := accessed address");
    }

    #[test]
    fn arm_halfword_register_offset_all_forms() {
        // Gold: clang-19.1.7 round-trips + mGBA decoder-arm.c (E0x post-index
        // decodes as fmt=10A5/20A5 = POST_INCREMENT|WRITEBACK|REGISTER_OFFSET).
        // Golden 1 -- the exact emibios ObjAffineSet word `strh r12, [r1], r3`
        // (0xE081C0B3): halfword store at [r1], then r1 += r3.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE081_C0B3, 0);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[1] = 0x0200_0000;
        cpu.r[3] = 2;
        cpu.r[12] = 0x1234_ABCD;
        cpu.step_arm(&mut bus);
        assert_eq!(bus.read16(0x0200_0000, 0, false), 0xABCD, "halfword at [r1]");
        assert_eq!(cpu.r[1], 0x0200_0002, "post-index: r1 += r3");

        // Golden 2 -- plain store, no writeback: `strh r0, [r1, r2]`
        // (0xE18100B2): store at r1+r2, r1 unchanged.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE181_00B2, 0);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[1] = 0x0200_0000;
        cpu.r[2] = 4;
        cpu.r[0] = 0x9999;
        cpu.step_arm(&mut bus);
        assert_eq!(bus.read16(0x0200_0004, 0, false), 0x9999);
        assert_eq!(cpu.r[1], 0x0200_0000, "plain: r1 unchanged");

        // Golden 3 -- pre-index store: `strh r0, [r1, r2]!` (0xE1A100B2):
        // store at r1+r2, r1 := r1+r2.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE1A1_00B2, 0);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[1] = 0x0200_0000;
        cpu.r[2] = 6;
        cpu.r[0] = 0x4444;
        cpu.step_arm(&mut bus);
        assert_eq!(bus.read16(0x0200_0006, 0, false), 0x4444);
        assert_eq!(cpu.r[1], 0x0200_0006, "pre-index: r1 := accessed address");

        // Golden 4 -- post-index load: `ldrh r0, [r1], r2` (0xE09100B2):
        // load from [r1], r1 += r2.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE091_00B2, 0);
        bus.put16(0x0200_0000, 0xBEEF);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[1] = 0x0200_0000;
        cpu.r[2] = 2;
        cpu.r[0] = 0;
        cpu.step_arm(&mut bus);
        assert_eq!(cpu.r[0], 0xBEEF, "load from [r1]");
        assert_eq!(cpu.r[1], 0x0200_0002, "post-index load: r1 += r2");

        // Golden 5 -- U=0 plain store: `strh r0, [r1, -r2]` (0xE10100B2):
        // store at r1-r2, r1 unchanged.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE101_00B2, 0);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[1] = 0x0200_0010;
        cpu.r[2] = 4;
        cpu.r[0] = 0x5555;
        cpu.step_arm(&mut bus);
        assert_eq!(bus.read16(0x0200_000C, 0, false), 0x5555);
        assert_eq!(cpu.r[1], 0x0200_0010, "U=0 plain: r1 unchanged");

        // Golden 6 -- ldrsh sign-extends: `ldrsh r0, [r1, r2]` (0xE19100F2).
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE191_00F2, 0);
        bus.put16(0x0200_0008, 0x8000);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[1] = 0x0200_0000;
        cpu.r[2] = 8;
        cpu.r[0] = 0;
        cpu.step_arm(&mut bus);
        assert_eq!(cpu.r[0], 0xFFFF_8000, "ldrsh sign-extends 0x8000");

        // Golden 7 -- ldrsb post-index: `ldrsb r0, [r1], r2` (0xE09100D2).
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE091_00D2, 0);
        bus.write8(0x0200_0000, 0x80, 0);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[1] = 0x0200_0000;
        cpu.r[2] = 1;
        cpu.r[0] = 0;
        cpu.step_arm(&mut bus);
        assert_eq!(cpu.r[0], 0xFFFF_FF80, "ldrsb sign-extends 0x80");
        assert_eq!(cpu.r[1], 0x0200_0001, "ldrsb post-index: r1 += r2");
    }

    #[test]
    fn arm_single_transfer_register_offset_post_index() {
        // Word/byte family post-index register offset (bit24=0): clang's
        // `str r0, [r1], r2` = 0xE6810002, `ldr r0, [r1], r2` = 0xE6910002,
        // `strb r0, [r1], r2` = 0xE6C10002; mGBA decodes these as
        // POST_INCREMENT|WRITEBACK (fmt=10A5/20A5). Before the fix the
        // register path ignored bit24 and always used pre-index semantics.
        // Golden 1 -- str post-index.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE681_0002, 0);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[1] = 0x0200_0000;
        cpu.r[2] = 4;
        cpu.r[0] = 0xDEAD_BEEF;
        cpu.step_arm(&mut bus);
        assert_eq!(bus.read32(0x0200_0000, 0, false), 0xDEAD_BEEF, "word at [r1]");
        assert_eq!(cpu.r[1], 0x0200_0004, "post-index: r1 += r2");

        // Golden 2 -- ldr post-index.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE691_0002, 0);
        bus.write32(0x0200_0000, 0x1234_5678, 0);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[1] = 0x0200_0000;
        cpu.r[2] = 8;
        cpu.r[0] = 0;
        cpu.step_arm(&mut bus);
        assert_eq!(cpu.r[0], 0x1234_5678, "load from [r1]");
        assert_eq!(cpu.r[1], 0x0200_0008, "ldr post-index: r1 += r2");

        // Golden 3 -- strb post-index (U=0 variant check not needed; bit24=0
        // is the only post-index marker in this family).
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE6C1_0002, 0);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[1] = 0x0200_0000;
        cpu.r[2] = 2;
        cpu.r[0] = 0x1234_5678;
        cpu.step_arm(&mut bus);
        assert_eq!(bus.read8(0x0200_0000, 0, false), 0x78, "byte at [r1]");
        assert_eq!(cpu.r[1], 0x0200_0002, "strb post-index: r1 += r2");
    }

    #[test]
    fn arm_halfword_branch_does_not_steal_data_processing() {
        // Safety of the unified halfword-register branch condition
        // (bit25=0 && bit22=0 && [11:8]=0 && [7:4] in {B,D,F}): data-processing
        // words whose bits could otherwise match must still execute as DP.
        // Empirically verified against clang-19.1.7 + mGBA:
        //   - DP immediates carry bit25=1 (excluded),
        //   - DP immediate-shift operands give [7:4] in {8,9,A,C,E} (bit4=0),
        //   - DP register-shift operands carry [11:8]=Rs (excluded by [11:8]=0
        //     for Rs>=9, the only ones whose [7:4] would land in {B,D,F}).
        // Golden 1 -- `add r0, r1, #0xB0` (0xE28100B0): imm nibble B at [7:4],
        // bit25=1. Must compute r0 = r1 + 176.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE281_00B0, 0);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[1] = 0x100;
        cpu.r[0] = 0;
        cpu.step_arm(&mut bus);
        assert_eq!(cpu.r[0], 0x1B0, "add imm: not stolen by halfword branch");

        // Golden 2 -- `and r0, r1, r2, lsr #1` (0xE00100A2): [7:4]=A.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE001_00A2, 0);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[1] = 0xF0;
        cpu.r[2] = 0x30;
        cpu.r[0] = 0;
        cpu.step_arm(&mut bus);
        assert_eq!(cpu.r[0], 0x10, "and lsr#1: not stolen");

        // Golden 3 -- `add r0, r1, r2, lsr r10` (0xE0810A32): register-shift
        // DP with Rs=r10 -> [11:8]=A, [7:4]=3. Must compute r0 = r1 + (r2 >> 1).
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE081_0A32, 0);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[1] = 0xFF;
        cpu.r[2] = 0x100;
        cpu.r[10] = 1;
        cpu.r[0] = 0;
        cpu.step_arm(&mut bus);
        assert_eq!(cpu.r[0], 0x17F, "add reg-shift r10: r1 + (r2 >> 1) = 0xFF + 0x80");
    }

    #[test]
    fn arm_ldmia_writeback_base_in_list_load_wins() {
        // LDMIA with writeback and the base register in the list: the
        // LOADED value wins, the writeback is suppressed. The SpongeBob
        // sound mixer header load `ldm r0!, {r0, r1, r2, r3}` (0xE8B0000F)
        // loads the channel-array pointer into r0 and reads channel
        // structs from it next; a writeback would clobber r0 with the
        // old base+16 and the mixer would convert flag words instead
        // of audio (post-intro square-wave bug).
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE8B0_000F, 0); // ldm r0!, {r0, r1, r2, r3}
        bus.write32(0x0300_7F44, 0x0300_10E0, 0); // header[0]: channel array
        bus.write32(0x0300_7F48, 0x0300_12F8, 0); // header[1]: dst
        bus.write32(0x0300_7F4C, 0x108, 0); // header[2]: len
        bus.write32(0x0300_7F50, 0x3DC, 0); // header[3]: threshold
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[0] = 0x0300_7F44;
        cpu.step_arm(&mut bus);
        assert_eq!(cpu.r[0], 0x0300_10E0, "LDMIA base in list: loaded value wins");
        assert_eq!(cpu.r[1], 0x0300_12F8);
        assert_eq!(cpu.r[2], 0x108);
        assert_eq!(cpu.r[3], 0x3DC);

        // LDMIA with writeback, base NOT in the list: writeback applies.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE8B0_000E, 0); // ldm r0!, {r1, r2, r3}
        bus.write32(0x0300_7F44, 0x1111_1111, 0);
        bus.write32(0x0300_7F48, 0x2222_2222, 0);
        bus.write32(0x0300_7F4C, 0x3333_3333, 0);
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[0] = 0x0300_7F44;
        cpu.step_arm(&mut bus);
        assert_eq!(cpu.r[0], 0x0300_7F44 + 12, "base not in list: writeback");
        assert_eq!(cpu.r[1], 0x1111_1111);
        assert_eq!(cpu.r[3], 0x3333_3333);

        // LDMDB with writeback and the base in the list: writeback is
        // kept (only LDMIA suppresses it). `ldmdb r11!, {r4-r11, lr}`
        // (0xEB3BAFF0): r11 becomes the low block address, the other
        // registers take the stacked values.
        let mut cpu = Cpu::new();
        let mut bus = TestBus::new();
        bus.write32(0x0800_0000, 0xE93B4FF0, 0); // ldmdb r11!, {r4-r11, lr}
        for i in 0..9u32 {
            bus.write32(0x0300_7F50 + 4 * i, 0xA000_0000 + i, 0);
        }
        cpu.r[15] = 0x0800_0000 + 8;
        cpu.r[11] = 0x0300_7F74;
        cpu.step_arm(&mut bus);
        assert_eq!(cpu.r[11], 0x0300_7F50, "LDMDB: writeback kept");
        assert_eq!(cpu.r[4], 0xA000_0000);
        eprintln!("DEBUG r11={:#010x} r4={:#010x} r14={:#010x} mem={:#010x}", cpu.r[11], cpu.r[4], cpu.r[14], bus.read32(0x0300_7F6C, 0, false));
        assert_eq!(cpu.r[14], 0xA000_0008);
    }
}


