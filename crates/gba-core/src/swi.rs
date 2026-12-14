//! swi.rs -- native SWI service routines (BIOS-less bridge).
//!
//! Each service mirrors the emibios BIOS handler (emibios-src `src/swi/**.s`)
//! and the GBA retail BIOS calling convention. The ROM-visible contract is the
//! register results (r0/r1/r3) plus any memory written; cycle counts are NOT
//! reproduced (native services run at emulator speed, not BIOS timing -- the
//! emibios PRE/POST pads and loop budgets have no meaning here).
//!
//! Verification: CPU-level parity gates in `gba-tests/tests/swi_*_cpu.rs`.
//! Their vectors are ported from the emibios Zig test-suite
//! (`emibios-src/tests/**/*_test.zig`) -- the ground truth the SWITESTS ROM
//! itself checks against -- plus the retail-semantics cross-check.
//!
//! Dispatch: `Cpu::svc_call(num, bus)` routes a SWI by its number byte
//! (ARM `swi #(n<<16)` -> imm24>>16, Thumb `swi n` -> imm8). The dispatch site
//! in cpu.rs runs the service right after the SVC exception is taken, exactly
//! like the original SWI #6 (Div) bridge.

use crate::bus::MemBus;
use crate::cpu::{Cpu, MODE_IRQ, MODE_SVC, MODE_USR};

/// Source-region guard mask (GBATEK / emibios `SRC_REGION_MASK`): a source
/// address with no bit set here lies in the BIOS region, so copy/fill and
/// decompression services skip the transfer and leave the destination intact.
const SRC_REGION_MASK: u32 = 0x0E00_0000;

impl Cpu {
    /// Route a native SWI by number. Unknown numbers are a documented no-op
    /// (the BIOS-less bridge only covers the services a ROM actually calls;
    /// see docs/swi-gap-report.md).
    pub fn svc_call<B: MemBus>(&mut self, num: u8, bus: &mut B) {
        // GBA_SWI_DEBUG=1: dump every native SWI dispatch (diagnostics only,
        // never affects goldens -- the env var is unset in all test runs).
        if std::env::var_os("GBA_SWI_DEBUG").is_some() {
            eprintln!(
                "swi num={num:#04x} r0={:#010x} r1={:#010x} r2={:#010x} r3={:#010x} lr={:#010x}",
                self.r[0],
                self.r[1],
                self.r[2],
                self.r[3],
                self.r[14]
            );
        }
        match num {
            0x00 => self.svc_soft_reset(bus),
            0x01 => self.svc_register_ram_reset(bus),
            0x02 => self.svc_halt(bus),
            0x03 => self.svc_stop(bus),
            0x04 => self.svc_intr_wait(bus, false),
            0x05 => self.svc_intr_wait(bus, true),
            0x06 => self.svc_div(),
            0x07 => self.svc_div_arm(),
            0x08 => self.svc_sqrt(),
            0x09 => self.svc_arc_tan(),
            0x0A => self.svc_arc_tan2(),
            0x0E => self.svc_bg_affine_set(bus),
            0x0F => self.svc_obj_affine_set(bus),
            0x0B => self.svc_cpu_set(bus),
            0x0C => self.svc_cpu_fast_set(bus),
            0x0D => self.svc_get_bios_checksum(),
            0x16 => self.svc_diff8_wram(bus),
            0x17 => self.svc_diff8_vram(bus),
            0x18 => self.svc_diff16(bus),
            0x14 => self.svc_rl_uncomp_wram(bus),
            0x15 => self.svc_rl_uncomp_vram(bus),
            0x11 => self.svc_lz77_uncomp_wram(bus),
            0x12 => self.svc_lz77_uncomp_vram(bus),
            0x10 => self.svc_bit_unpack(bus),
            0x13 => self.svc_huff_uncomp(bus),
            0x19 => self.svc_sound_bias(bus),
            0x1F => self.svc_midi_key2_freq(bus),
            _ => {
                // Record for the debug logger (debuglog.rs dumps the log);
                // still a documented no-op so goldens never change.
                if self.swi_unimpl.len() < 256 {
                    self.swi_unimpl.push((self.r[15], num));
                }
                if std::env::var_os("GBA_SWI_DEBUG").is_some() {
                    eprintln!("swi UNIMPLEMENTED num={num:#04x}");
                }
            } // unimplemented SWI: no-op
        }
    }

    // ------------------------------------------------------------------
    // SWI 0x00 -- SoftReset, 0x01 -- RegisterRamReset, 0x02 -- Halt,
    // SWI 0x03 -- Stop
    //
    // Effect-exact ports of emibios `swi/system/soft_reset.s`,
    // `swi/memory/register_ram_reset.s`, `swi/power/halt.s` and
    // `swi/power/stop.s`. emibios's cycle padding (TPAD/t_pad4, guard_pad)
    // is deliberately NOT replicated: the native bridge services are not
    // cycle-pinned to retail (same policy as every other service here);
    // register/memory effects and write order are 1:1.
    // ------------------------------------------------------------------
    /// SWI 0x01 -- RegisterRamReset (emibios `register_ram_reset.s`).
    ///
    /// `r0` = reset flags: bit0 EWRAM, bit1 IWRAM, bit2 Palette, bit3 VRAM,
    /// bit4 OAM, bit5 SIO, bit6 Sound, bit7 other IO. Clear order: other IO,
    /// sound, SIO, EWRAM, Palette, VRAM, OAM, then IWRAM last (its top 0x200
    /// bytes survive -- they hold the live BIOS stack). DISPCNT is forced to
    /// 0x80 (blank) at entry, re-blanked after the other-IO clear, and
    /// blanked again unconditionally at the end.
    pub fn svc_register_ram_reset<B: MemBus>(&mut self, bus: &mut B) {
        let flags = self.r[0];
        let pc = self.r[15];
        // Entry preamble (every flag set): DISPCNT = 0x80 forced blank,
        // 0x04000114 = 0x8000, SIOCNT byte = 7.
        bus.write16(0x0400_0000, 0x0080, pc);
        bus.write16(0x0400_0114, 0x8000, pc);
        bus.write8(0x0400_0120, 7, pc);
        // ---- other IO (bit 7) ----
        if flags & 0x80 != 0 {
            Self::ram_reset_fill(bus, 0x0400_0000, 0x18, pc); // IO 0x00..0x5F = 0
            bus.write16(0x0400_0000, 0x0080, pc); // DISPCNT = 0x80 once more
            // IE = 0. IF (0x04000202) is write-1-to-clear: emibios's zero
            // word write over 0x04000200 covers IE+IF, but a 0 write to a W1C
            // register is a no-op -- mirrored exactly.
            bus.write16(0x0400_0200, 0, pc);
            bus.write16(0x0400_0202, 0, pc);
            bus.write16(0x0400_0204, 0, pc); // WAITCNT = 0 (slow ROM waits)
            bus.write16(0x0400_0208, 0, pc); // IME = 0
            // BG2/BG3 window bases = 0x0100 (identity scale).
            bus.write16(0x0400_0020, 0x0100, pc);
            bus.write16(0x0400_0026, 0x0100, pc);
            bus.write16(0x0400_0030, 0x0100, pc);
            bus.write16(0x0400_0036, 0x0100, pc);
            // DMA/timer block 0x040000B0..0x0400010F = 0 (Timer0 disable).
            Self::ram_reset_fill(bus, 0x0400_00B0, 0x18, pc);
        }
        // ---- sound (bit 6) ----
        if flags & 0x40 != 0 {
            Self::ram_reset_fill(bus, 0x0400_0060, 0x08, pc); // 0x04000060..0x7F = 0
            bus.write16(0x0400_0080, 0, pc); // SOUNDCNT_L = 0
            bus.write16(0x0400_0082, 0x000E, pc); // SOUNDCNT_H = 0x000E
            bus.write16(0x0400_0084, 0, pc); // SOUNDCNT_X = 0
            bus.write16(0x0400_0084, 0x0080, pc); // SOUNDCNT_X = 0x80: on, wave writable
            // Zero Wave RAM bank 0 (0x04000090..0x9F) via SOUND3CNT_L = 0 ...
            bus.write16(0x0400_0070, 0, pc);
            for off in (0x0400_0090u32..=0x0400_009Eu32).step_by(2) {
                bus.write16(off, 0, pc);
            }
            // ... then bank 1 (SOUND3CNT_L = 0x40).
            bus.write16(0x0400_0070, 0x40, pc);
            for off in (0x0400_0090u32..=0x0400_009Eu32).step_by(2) {
                bus.write16(off, 0, pc);
            }
            // SOUNDBIAS: clear the amplitude-cycle bits, keep the level.
            let bias = bus.read16(0x0400_0088, pc, false);
            bus.write16(0x0400_0088, bias & 0x03FF, pc);
            bus.write16(0x0400_0070, 0x70, pc); // SOUND3CNT_L = 0x70
            bus.write16(0x0400_0084, 0, pc); // SOUNDCNT_X: sound enable off
            bus.write32(0x0400_00A0, 0, pc); // FIFO A = 0
            bus.write32(0x0400_00A4, 0, pc);
        }
        // ---- SIO (bit 5) ----
        if flags & 0x20 != 0 {
            for a in (0x0400_0120u32..0x0400_0130u32).step_by(4) {
                bus.write32(a, 0, pc); // SIOCNT block = 0 in the caller's mode
            }
            bus.write32(0x0400_0130, 0, pc);
            bus.write32(0x0400_0134, 0x8000, pc); // RCNT = 0x8000 (general-purpose)
            bus.write32(0x0400_0138, 0, pc);
            bus.write32(0x0400_013C, 0, pc);
            Self::ram_reset_fill(bus, 0x0400_0140, 0x18, pc); // JOYCNT 0x04000140..0x19F = 0
            bus.write16(0x0400_0114, 0, pc);
        }
        // ---- EWRAM (bit 0; CpuFastSet rounds 0xFFFF up to 0x10000 words) ----
        if flags & 0x01 != 0 {
            Self::ram_reset_fill(bus, 0x0200_0000, 0xFFFF, pc);
        }
        // ---- Palette (bit 2) ----
        if flags & 0x04 != 0 {
            Self::ram_reset_fill(bus, 0x0500_0000, 0x100, pc);
        }
        // ---- VRAM (bit 3) ----
        if flags & 0x08 != 0 {
            Self::ram_reset_fill(bus, 0x0600_0000, 0x6000, pc);
        }
        // ---- OAM (bit 4) ----
        if flags & 0x10 != 0 {
            Self::ram_reset_fill(bus, 0x0700_0000, 0x100, pc);
        }
        // ---- IWRAM (bit 1, last; the top 0x200 bytes survive) ----
        if flags & 0x02 != 0 {
            Self::ram_reset_fill(bus, 0x0300_0000, 0x1F80, pc);
        }
        // Final: DISPCNT = 0x80 once more (unconditional -- stays blank).
        bus.write16(0x0400_0000, 0x0080, pc);
    }

    /// Zero-fill `count_words` 32-bit words at `dst` through the bus, with
    /// the same 8-word-block round-up emibios's CpuFastSet fill applies (its
    /// fill source is a zero word on the emibios stack; the effect is
    /// dst = 0). Word writes match the CpuFastSet path the --bios run takes.
    fn ram_reset_fill<B: MemBus>(bus: &mut B, dst: u32, count_words: u32, pc: u32) {
        let blocks = count_words.wrapping_add(7) / 8;
        let total_words = blocks.wrapping_mul(8);
        for i in 0..total_words {
            bus.write32(dst.wrapping_add(i.wrapping_mul(4)), 0, pc);
        }
    }

    /// SWI 0x02 -- Halt (emibios `halt.s`): HALTCNT (0x04000301) = 0. The
    /// bus latches a halt request on any HALTCNT write with bit0 = 0; the
    /// CPU parks at the next boundary and wakes on (IE & IF) != 0 -- the
    /// existing HALT machinery ("halt until an enabled interrupt fires").
    pub fn svc_halt<B: MemBus>(&mut self, bus: &mut B) {
        bus.write8(0x0400_0301, 0, self.r[15]);
    }

    /// SWI 0x03 -- Stop (emibios `stop.s`): HALTCNT = 0x80 (low-power stop).
    /// bit0 = 0 latches the same halt request, so the CPU parks and wakes on
    /// (IE & IF) != 0. DEVIATION (documented): real stop mode wakes only on
    /// keypad/serial interrupts; no ROM in the test set calls Stop, and the
    /// bridge reuses the HALT wake rule instead of modelling oscillator stop.
    pub fn svc_stop<B: MemBus>(&mut self, bus: &mut B) {
        bus.write8(0x0400_0301, 0x80, self.r[15]);
    }

    /// SWI 0x00 -- SoftReset (emibios `soft_reset.s`): never returns. The
    /// entrypoint comes from the flag byte at 0x03007FFA (read via the IWRAM
    /// mirror 0x03FFFFFA, as emibios does): 0 -> ROM (0x08000000), any other
    /// value -> RAM (0x02000000). Resets the SVC/IRQ/SYS stacks, clears
    /// lr/SPSR of SVC+IRQ, clears the protected top 0x200 bytes of IWRAM,
    /// zeroes r0-r12 and jumps to the entrypoint in ARM state. Final mode:
    /// SYS (our MODE_USR slot 0, same bank as emibios 0x1F), I = 0 (emibios
    /// `msr cpsr_cf` lands with the IRQ mask clear).
    pub fn svc_soft_reset<B: MemBus>(&mut self, bus: &mut B) {
        let flag = bus.read8(0x03FF_FFFA, self.r[15], false);
        let entry: u32 = if flag == 0 { 0x0800_0000 } else { 0x0200_0000 };
        // reset_modes: switch to SYS (banks the outgoing r13/r14), then reset
        // the SVC/IRQ/SYS stack banks. (emibios's SYS block leaves lr_sys
        // alone; switch_mode already loaded the banked value.)
        self.switch_mode(MODE_USR);
        self.sp_bank[Cpu::bank_idx(MODE_SVC)] = 0x0300_7FE0;
        self.r14_bank[Cpu::bank_idx(MODE_SVC)] = 0;
        self.spsr_bank[Cpu::bank_idx(MODE_SVC)] = 0;
        self.sp_bank[Cpu::bank_idx(MODE_IRQ)] = 0x0300_7FA0;
        self.r14_bank[Cpu::bank_idx(MODE_IRQ)] = 0;
        self.spsr_bank[Cpu::bank_idx(MODE_IRQ)] = 0;
        self.sp_bank[Cpu::bank_idx(MODE_USR)] = 0x0300_7F00;
        self.r[13] = 0x0300_7F00; // current SP = SYS stack
        self.cpsr &= !(1 << 7); // I = 0 (emibios msr cpsr_cf keeps flags)
        // Clear IWRAM 0x03007E00..0x03007FFF (the protected 0x200 bytes).
        for a in (0x0300_7E00u32..0x0300_8000u32).step_by(4) {
            bus.write32(a, 0, self.r[15]);
        }
        // Zero r0-r12 (emibios loads them from the just-cleared region).
        for i in 0..13 {
            self.r[i] = 0;
        }
        // Jump to the entrypoint in ARM state (both entrypoints are even).
        self.thumb = false;
        self.cpsr &= !(1 << 24);
        self.r[15] = entry.wrapping_add(8); // fetch resumes at `entry`
    }

    // ------------------------------------------------------------------
    // SWI 0x04 -- IntrWait / SWI 0x05 -- VBlankIntrWait
    // ------------------------------------------------------------------
    /// emibios `intr_wait.s` contract (mirrors the retail BIOS):
    /// - `r1` = flags to wait for. `r0 != 0` (SWI 0x05 forces r0 = 1, r1 = 1)
    ///   discards stale matched flags and waits for a NEW one; `r0 == 0`
    ///   returns immediately when a waited flag is already set.
    /// - The wait parks the CPU (halted) at the SVC shim; the wait loop
    ///   (emibios `.intr_wait_check`) runs at the resume gate in `Cpu::step`
    ///   once the IRQ handler has returned. The polled flags word is the
    ///   native `intr_flag_word` CPU field, OR-ed in `poll_irq` whenever an
    ///   IRQ exception is taken.
    /// - Return: r0 = matched (acked) flags, r1 unchanged, r3 = 0.
    pub fn svc_intr_wait<B: MemBus>(&mut self, bus: &mut B, vblank: bool) {
        let mask: u16 = if vblank { 1 } else { self.r[1] as u16 };
        let word = self.intr_flag_word;
        let matched = mask & word;
        if std::env::var_os("GBA_IWAIT_DEBUG").is_some() {
            eprintln!(
                "[iwait] svc_intr_wait vblank={vblank} r0={:08x} mask={:04x} word={:04x} matched={:04x}",
                self.r[0], mask, word, matched
            );
        }
        // emibios r0 == 0 path (.intr_wait_check0): return immediately if a
        // waited flag is already set (acked on the way out). emibios leaves
        // IME = 1 on this exit (strb r4 before the beq), so mirror that.
        if !vblank && self.r[0] == 0 && matched != 0 {
            self.intr_flag_word = word & !matched;
            bus.write16(0x0400_0208, 1, self.r[15]); // IME = 1 (emibios)
            self.r[0] = matched as u32;
            self.r[3] = 0;
            return;
        }
        // Otherwise: ack the currently-matched flags (emibios .intr_wait_ack
        // -- the "discard stale flag" half of VBlankIntrWait), force IME = 1
        // ("a pending IRQ is taken here"), and park.
        if matched != 0 {
            self.intr_flag_word = word & !matched;
        }
        bus.write16(0x0400_0208, 1, self.r[15]); // IME = 1 (emibios strb r4)
        self.intr_wait_mask = mask;
        self.intr_wait_active = true;
        self.halted = true;
    }

    // ------------------------------------------------------------------
    // SWI 0x0D -- GetBiosChecksum
    // ------------------------------------------------------------------
    /// r0 = 0xBAAE187F (retail BIOS checksum), r1 = 1, r3 = 0x4000 (end of
    /// BIOS); r2 and the rest preserved. Mirrors emibios `get_bios_checksum.s`
    /// and the Zig `GetBiosChecksum fingerprint` vectors.
    pub fn svc_get_bios_checksum(&mut self) {
        self.r[0] = 0xBAAE_187F;
        self.r[1] = 1;
        self.r[3] = 0x4000;
    }

    // ------------------------------------------------------------------
    // SWI 0x0B -- CpuSet
    // ------------------------------------------------------------------
    /// Block copy/fill of 16- or 32-bit units. Entry r0 = src, r1 = dst,
    /// r2 = mode word: low 21 bits = count, bit 24 = fill, bit 26 = 32-bit.
    /// Mirrors emibios `cpu_set.s` (Thumb `swi_CpuSet`) and the Zig
    /// `CpuSet` vectors. r3 = 0x170 residue on every path; r4+ untouched.
    pub fn svc_cpu_set<B: MemBus>(&mut self, bus: &mut B) {
        let src = self.r[0];
        let dst = self.r[1];
        let mode = self.r[2];
        let count = mode & 0x001F_FFFF;
        let fill = (mode >> 24) & 1 != 0;
        let word32 = (mode >> 26) & 1 != 0;

        // Source-region guard: BIOS-region source -> skip, dest untouched.
        if src & SRC_REGION_MASK == 0 {
            self.r[3] = 0x170;
            return;
        }
        // count == 0 -> no transfer.
        if count == 0 {
            self.r[3] = 0x170;
            return;
        }
        // End guard: (src + count*4) with no region bits -> skip. (The emibios
        // computes ((src+count*4) << 4) >> 29 == 0, i.e. exactly the
        // 0x0E000000 field >> 25 of src+count*4.)
        if (src.wrapping_add(count.wrapping_mul(4)) & SRC_REGION_MASK) == 0 {
            self.r[3] = 0x170;
            return;
        }

        if word32 {
            let bytes = count.wrapping_mul(4);
            if fill {
                let v = bus.read32(src, self.r[15], false);
                for i in 0..count {
                    bus.write32(dst.wrapping_add(i.wrapping_mul(4)), v, self.r[15]);
                }
                // 32-bit fill advances r1 (emibios also bumps r0 by 4 via the
                // single ldmia; replicated for faithfulness).
                self.r[0] = src.wrapping_add(4);
                self.r[1] = dst.wrapping_add(bytes);
            } else {
                for i in 0..count {
                    let w = bus.read32(src.wrapping_add(i.wrapping_mul(4)), self.r[15], false);
                    bus.write32(dst.wrapping_add(i.wrapping_mul(4)), w, self.r[15]);
                }
                self.r[0] = src.wrapping_add(bytes);
                self.r[1] = dst.wrapping_add(bytes);
            }
        } else {
            // 16-bit units: halfword ldrh/strh, no pointer writeback.
            if fill {
                let v = bus.read16(src, self.r[15], false) as u32;
                for i in 0..count {
                    bus.write16(dst.wrapping_add(i.wrapping_mul(2)), v as u16, self.r[15]);
                }
            } else {
                for i in 0..count {
                    let h = bus.read16(src.wrapping_add(i.wrapping_mul(2)), self.r[15], false);
                    bus.write16(dst.wrapping_add(i.wrapping_mul(2)), h, self.r[15]);
                }
            }
            // r0/r1 unchanged on the 16-bit paths.
        }
        self.r[3] = 0x170;
    }

    // ------------------------------------------------------------------
    // SWI 0x0C -- CpuFastSet
    // ------------------------------------------------------------------
    /// 32-bit copy/fill in 8-word (32-byte) blocks; the count rounds up to a
    /// whole block. Entry r0 = src, r1 = dst, r2 = mode word (low 21 bits =
    /// count, bit 24 = fill). Mirrors emibios `cpu_set.s` (ARM
    /// `swi_CpuFastSet`) and the Zig `CpuFastSet` vectors. Copy advances
    /// r0/r1 past the last block, fill advances r1 only; r3 = 0x170 on the
    /// guard skip, the fill value after a fill, untouched on count 0.
    pub fn svc_cpu_fast_set<B: MemBus>(&mut self, bus: &mut B) {
        let src = self.r[0];
        let dst = self.r[1];
        let mode = self.r[2];
        let count = mode & 0x001F_FFFF;
        let fill = (mode >> 24) & 1 != 0;

        if count == 0 {
            return; // r3 untouched (documented)
        }
        // Source-region guard.
        if src & SRC_REGION_MASK == 0 {
            self.r[3] = 0x170;
            return;
        }

        let blocks = count.wrapping_add(7) / 8; // round up to 8-word blocks
        let total_words = blocks.wrapping_mul(8);
        let bytes = total_words.wrapping_mul(4);

        if fill {
            let v = bus.read32(src, self.r[15], false);
            for i in 0..total_words {
                bus.write32(dst.wrapping_add(i.wrapping_mul(4)), v, self.r[15]);
            }
            self.r[1] = dst.wrapping_add(bytes);
            self.r[3] = v;
        } else {
            for i in 0..total_words {
                let w = bus.read32(src.wrapping_add(i.wrapping_mul(4)), self.r[15], false);
                bus.write32(dst.wrapping_add(i.wrapping_mul(4)), w, self.r[15]);
            }
            self.r[0] = src.wrapping_add(bytes);
            self.r[1] = dst.wrapping_add(bytes);
            // Residual: word[1] of the last 8-word block (emibios ldmia maps
            // block words 0..7 onto r2..r9, so r3 holds block word 1). Not
            // ROM-pinned; documented for parity with the asm register map.
            self.r[3] = bus.read32(
                dst.wrapping_add(bytes).wrapping_sub(32).wrapping_add(4),
                self.r[15],
                false,
            );
        }
    }

    // ------------------------------------------------------------------
    // SWI 0x16 / 0x17 / 0x18 -- Diff unfilters (prefix-difference inverse)
    // ------------------------------------------------------------------
    // Source layout (all three): a 32-bit header word at `src` whose bits
    // 8-31 hold the data size in bytes (bits 0-7 are a format tag), then the
    // diff stream at src+4. Mirrors emibios `diff.s` + the Zig
    // `DiffUnFilter` vectors (codec.diff8 / codec.diff16).

    /// SWI 0x16 Diff8bitUnfilterWrite8bit (WRAM): byte diffs, byte writes.
    /// out[i] = (out[i-1] + diff[i]) & 0xff, prev = 0 (wrapping, not clamp).
    /// Single source-region guard (src): BIOS-region source -> header read but
    /// nothing written (r0 = src+4, r1 unchanged, r3 = 0x170).
    pub fn svc_diff8_wram<B: MemBus>(&mut self, bus: &mut B) {
        let src = self.r[0];
        let dst = self.r[1];
        let size = (bus.read32(src, self.r[15], false) >> 8) & 0x00FF_FFFF;
        if src & SRC_REGION_MASK == 0 {
            self.r[0] = src.wrapping_add(4);
            self.r[3] = 0x170;
            return;
        }
        let mut prev: u8 = 0;
        for i in 0..size {
            let d = bus.read8(src.wrapping_add(4).wrapping_add(i), self.r[15], false);
            prev = prev.wrapping_add(d);
            bus.write8(dst.wrapping_add(i), prev, self.r[15]);
        }
        self.r[0] = src.wrapping_add(4).wrapping_add(size);
        self.r[1] = dst.wrapping_add(size);
        self.r[3] = 0x170;
    }

    /// SWI 0x17 Diff8bitUnfilterWrite16bit (VRAM): byte diffs, halfword writes.
    /// Same 8-bit running sum as 0x16, but output is packed into halfwords
    /// (out[2j] | out[2j+1]<<8); floor(size/2) halfwords are written and an
    /// odd trailing byte is read (prev advances) but not written. Dual
    /// source-region guard (src and src+size): out-of-region -> skip
    /// (r0 = src+4, r1 unchanged, r3 = 0x170).
    pub fn svc_diff8_vram<B: MemBus>(&mut self, bus: &mut B) {
        let src = self.r[0];
        let dst = self.r[1];
        let size = (bus.read32(src, self.r[15], false) >> 8) & 0x00FF_FFFF;
        let end = src.wrapping_add(4).wrapping_add(size);
        if (src & SRC_REGION_MASK) == 0 || (end & SRC_REGION_MASK) == 0 {
            self.r[0] = src.wrapping_add(4);
            self.r[3] = 0x170;
            return;
        }
        let mut prev: u8 = 0;
        let mut lo: u8 = 0;
        let mut j = 0u32;
        for i in 0..size {
            let d = bus.read8(src.wrapping_add(4).wrapping_add(i), self.r[15], false);
            prev = prev.wrapping_add(d);
            if i & 1 == 0 {
                lo = prev;
            } else {
                let hw = (lo as u32) | ((prev as u32) << 8);
                bus.write16(dst.wrapping_add(j.wrapping_mul(2)), hw as u16, self.r[15]);
                j = j.wrapping_add(1);
            }
        }
        self.r[0] = end;
        self.r[1] = dst.wrapping_add(j.wrapping_mul(2));
        self.r[3] = 0x170;
    }

    /// SWI 0x18 Diff16bitUnfilter: 16-bit diffs, halfword writes.
    /// out[i] = (out[i-1] + diff_hw[i]) & 0xffff, prev = 0. nhw = (size+1)>>1
    /// halfwords (rounds up, so an odd size reads/writes one byte past). Dual
    /// source-region guard -> skip (r0 = src+4, r3 = 0xba4). r3 = the last
    /// diff halfword the loop read for nhw >= 2, else the 0xba4 dispatch
    /// residue. r2 preserved.
    pub fn svc_diff16<B: MemBus>(&mut self, bus: &mut B) {
        let src = self.r[0];
        let dst = self.r[1];
        let size = (bus.read32(src, self.r[15], false) >> 8) & 0x00FF_FFFF;
        let end = src.wrapping_add(4).wrapping_add(size);
        if (src & SRC_REGION_MASK) == 0 || (end & SRC_REGION_MASK) == 0 {
            self.r[0] = src.wrapping_add(4);
            self.r[3] = 0xBA4;
            return;
        }
        let nhw = (size.wrapping_add(1)) >> 1;
        let mut prev: u16 = 0;
        let mut r3_val: u32 = 0xBA4;
        for i in 0..nhw {
            let d = bus.read16(
                src.wrapping_add(4).wrapping_add(i.wrapping_mul(2)),
                self.r[15],
                false,
            );
            prev = prev.wrapping_add(d);
            bus.write16(dst.wrapping_add(i.wrapping_mul(2)), prev, self.r[15]);
            if i >= 1 {
                r3_val = d as u32;
            }
        }
        self.r[0] = src.wrapping_add(4).wrapping_add(nhw.wrapping_mul(2));
        self.r[1] = dst.wrapping_add(nhw.wrapping_mul(2));
        self.r[3] = r3_val;
    }

    // ------------------------------------------------------------------
    // SWI 0x14 / 0x15 -- Run-Length unpack
    // ------------------------------------------------------------------
    /// Source layout: 32-bit header (bits 8-31 = decompressed size in bytes,
    /// type tag 0x30), then blocks of {flag byte, payload}. flag bit7 = 1 ->
    /// run of (flag & 0x7f) + 3 copies of the single following data byte;
    /// bit7 = 0 -> literal block of (flag & 0x7f) + 1 copied bytes. Blocks
    /// always run in full: a final block may overshoot the declared size (the
    /// signed remaining-count goes negative and the loop exits). Mirrors
    /// emibios `rl.s` + the Zig `RLUnComp` vectors (codec.rl).
    ///
    /// Returns the decompressed output bytes and the number of stream bytes
    /// consumed (from src+4).
    fn rl_decode<B: MemBus>(bus: &mut B, src: u32, size: u32, pc: u32) -> (Vec<u8>, u32) {
        let mut out: Vec<u8> = Vec::new();
        let mut sp = src.wrapping_add(4);
        let mut remaining: i32 = size as i32;
        while remaining > 0 {
            let flag = bus.read8(sp, pc, false);
            sp = sp.wrapping_add(1);
            if flag & 0x80 != 0 {
                let count = ((flag & 0x7f) as i32) + 3;
                let data = bus.read8(sp, pc, false);
                sp = sp.wrapping_add(1);
                for _ in 0..count {
                    out.push(data);
                }
                remaining -= count;
            } else {
                let count = ((flag & 0x7f) as i32) + 1;
                for _ in 0..count {
                    let b = bus.read8(sp, pc, false);
                    sp = sp.wrapping_add(1);
                    out.push(b);
                }
                remaining -= count;
            }
        }
        (out, sp.wrapping_sub(src.wrapping_add(4)))
    }

    /// SWI 0x14 RLUnCompReadNormalWrite8bit (WRAM): run-length, byte writes.
    /// r0 = src+4 + bytes consumed, r1 = dst + bytes written, r3 = 0x170,
    /// r2 preserved. size 0 / BIOS-region source -> nothing written.
    pub fn svc_rl_uncomp_wram<B: MemBus>(&mut self, bus: &mut B) {
        let src = self.r[0];
        let dst = self.r[1];
        let size = (bus.read32(src, self.r[15], false) >> 8) & 0x00FF_FFFF;
        if size == 0
            || (src & SRC_REGION_MASK) == 0
            || ((src.wrapping_add(size)) & SRC_REGION_MASK) == 0
        {
            self.r[0] = src.wrapping_add(4);
            self.r[3] = 0x170;
            return;
        }
        let (out, consumed) = Self::rl_decode(bus, src, size, self.r[15]);
        for (i, &b) in out.iter().enumerate() {
            bus.write8(dst.wrapping_add(i as u32), b, self.r[15]);
        }
        self.r[0] = src.wrapping_add(4).wrapping_add(consumed);
        self.r[1] = dst.wrapping_add(out.len() as u32);
        self.r[3] = 0x170;
    }

    /// SWI 0x15 RLUnCompReadNormalWrite16bit (VRAM): run-length, halfword
    /// buffered writes. Same decode as 0x14; output is packed into halfwords
    /// (out[2j] | out[2j+1]<<8), floor(len/2) halfwords written (an odd
    /// trailing byte is not written). r1 = dst + 2*floor(len/2), r3 = 0x170.
    pub fn svc_rl_uncomp_vram<B: MemBus>(&mut self, bus: &mut B) {
        let src = self.r[0];
        let dst = self.r[1];
        let size = (bus.read32(src, self.r[15], false) >> 8) & 0x00FF_FFFF;
        if size == 0
            || (src & SRC_REGION_MASK) == 0
            || ((src.wrapping_add(size)) & SRC_REGION_MASK) == 0
        {
            self.r[0] = src.wrapping_add(4);
            self.r[3] = 0x170;
            return;
        }
        let (out, consumed) = Self::rl_decode(bus, src, size, self.r[15]);
        let pairs = out.len() / 2;
        for j in 0..pairs {
            let hw = (out[2 * j] as u32) | ((out[2 * j + 1] as u32) << 8);
            bus.write16(dst.wrapping_add(j as u32 * 2), hw as u16, self.r[15]);
        }
        self.r[0] = src.wrapping_add(4).wrapping_add(consumed);
        self.r[1] = dst.wrapping_add(pairs as u32 * 2);
        self.r[3] = 0x170;
    }

    // ------------------------------------------------------------------
    // SWI 0x11 / 0x12 -- LZ77UnComp (WRAM / VRAM)
    // ------------------------------------------------------------------
    /// Shared type-1 LZ77 decoder (mirrors emibios `decompression/lz77.s`).
    /// The header is a 32-bit word: bits 8-31 = decompressed size, then a run
    /// of flag bytes each covering up to 8 blocks, MSB first. Flag bit 0 =
    /// literal (copy one source byte through); flag bit 1 = a two-byte
    /// back-reference b0,b1 with len = (b0>>4)+3 and disp = ((b0&0xf)<<8)|b1,
    /// copying `len` bytes from (dst - disp - 1) one byte at a time, so disp=0
    /// repeats the previous byte (RLE). Decodes into a fresh vector; a
    /// back-reference reads bytes it has already produced, so overlapping/RLE
    /// runs are reproduced exactly. `remaining` is decremented once per
    /// back-reference (not per copied byte), matching the BIOS counter; the
    /// copy loop always runs its full `len`, so a final back-reference may
    /// overshoot `size` (the Zig `final match overshoot` case relies on this).
    /// Returns the decoded bytes plus the stream bytes consumed (header excluded).
    fn lz77_decode<B: MemBus>(bus: &mut B, src: u32, size: u32, pc: u32) -> (Vec<u8>, u32) {
        let mut out: Vec<u8> = Vec::new();
        let mut sp = src.wrapping_add(4);
        let mut remaining: i32 = size as i32;
        let mut flag = bus.read8(sp, pc, false);
        sp = sp.wrapping_add(1);
        let mut bit = 0x80u8;
        while remaining > 0 {
            if flag & bit != 0 {
                // back-reference: b0 carries len and the high disp nibble,
                // b1 the low disp byte (read b0 twice in the BIOS for fixed
                // source-read timing; semantically one read).
                let b0 = bus.read8(sp, pc, false);
                sp = sp.wrapping_add(1);
                let b1 = bus.read8(sp, pc, false);
                sp = sp.wrapping_add(1);
                let len = ((b0 >> 4) as i32) + 3;
                let disp = (((b0 & 0x0f) as u32) << 8) | (b1 as u32);
                // Source is (out.len() - disp - 1). Copy len bytes one at a
                // time, reading each byte before pushing it so an overlapping
                // / RLE run (small disp) sees the bytes just produced.
                let src_base = out.len() as i64 - disp as i64 - 1;
                for i in 0..len {
                    let idx = src_base + i as i64;
                    let b = if idx >= 0 && (idx as usize) < out.len() {
                        out[idx as usize]
                    } else {
                        0 // degenerate back-reference past the start (malformed)
                    };
                    out.push(b);
                }
                remaining -= len;
            } else {
                // literal: one source byte copied through
                let b = bus.read8(sp, pc, false);
                sp = sp.wrapping_add(1);
                out.push(b);
                remaining -= 1;
            }
            bit >>= 1;
            if bit == 0 {
                // eight blocks consumed: load the next flag byte
                flag = bus.read8(sp, pc, false);
                sp = sp.wrapping_add(1);
                bit = 0x80;
            }
        }
        (out, sp.wrapping_sub(src.wrapping_add(4)))
    }

    /// SWI 0x11 LZ77UnCompReadNormalWrite8bit (WRAM): LZ77, byte writes.
    /// r0 = src+4 + bytes consumed, r1 = dst + bytes written, r3 = 0x170,
    /// r2 preserved. size 0 / BIOS-region source -> nothing written.
    pub fn svc_lz77_uncomp_wram<B: MemBus>(&mut self, bus: &mut B) {
        let src = self.r[0];
        let dst = self.r[1];
        let size = (bus.read32(src, self.r[15], false) >> 8) & 0x00FF_FFFF;
        if size == 0
            || (src & SRC_REGION_MASK) == 0
            || ((src.wrapping_add(size)) & SRC_REGION_MASK) == 0
        {
            self.r[0] = src.wrapping_add(4);
            self.r[3] = 0x170;
            return;
        }
        let (out, consumed) = Self::lz77_decode(bus, src, size, self.r[15]);
        for (i, &b) in out.iter().enumerate() {
            bus.write8(dst.wrapping_add(i as u32), b, self.r[15]);
        }
        self.r[0] = src.wrapping_add(4).wrapping_add(consumed);
        self.r[1] = dst.wrapping_add(out.len() as u32);
        self.r[3] = 0x170;
    }

    /// SWI 0x12 LZ77UnCompReadNormalWrite16bit (VRAM): the same LZ77 stream as
    /// 0x11, but the destination only takes 16-bit writes. Output is decoded
    /// byte-granular then packed into halfwords (out[2j] | out[2j+1]<<8);
    /// floor(len/2) halfwords are written (an odd trailing byte is not). This
    /// is the corrected variant: the retail BIOS buffers the low byte of each
    /// pair and reads back-reference sources straight from the destination, so
    /// a disp=0 RLE run reads a stale (not-yet-written) low byte and decodes
    /// to AB,00,00,00,... That bug is deliberately not reproduced here; for the
    /// well-formed even-length fixtures the Zig suite uses (min_disp >= 2) the
    /// two are observationally identical. r1 = dst + 2*floor(len/2), r3 = 0x170.
    pub fn svc_lz77_uncomp_vram<B: MemBus>(&mut self, bus: &mut B) {
        let src = self.r[0];
        let dst = self.r[1];
        let size = (bus.read32(src, self.r[15], false) >> 8) & 0x00FF_FFFF;
        if size == 0
            || (src & SRC_REGION_MASK) == 0
            || ((src.wrapping_add(size)) & SRC_REGION_MASK) == 0
        {
            self.r[0] = src.wrapping_add(4);
            self.r[3] = 0x170;
            return;
        }
        let (out, consumed) = Self::lz77_decode(bus, src, size, self.r[15]);
        let pairs = out.len() / 2;
        for j in 0..pairs {
            let hw = (out[2 * j] as u32) | ((out[2 * j + 1] as u32) << 8);
            bus.write16(dst.wrapping_add(j as u32 * 2), hw as u16, self.r[15]);
        }
        self.r[0] = src.wrapping_add(4).wrapping_add(consumed);
        self.r[1] = dst.wrapping_add(pairs as u32 * 2);
        self.r[3] = 0x170;
    }

    // ------------------------------------------------------------------
    // SWI 0x10 -- BitUnpack
    // ------------------------------------------------------------------
    /// SWI 0x10 BitUnpack: expand packed bit units into wider units with an
    /// additive offset. r0 = source (packed data), r1 = destination (32-bit
    /// aligned), r2 = pointer to an 8-byte BitUnpackInfo { u16 src_len; u8
    /// src_width; u8 dest_width; u32 data_offset }. Source units are read
    /// LSB-first (src_width bits each); a nonzero unit outputs (unit + offset),
    /// a zero unit outputs offset when data_offset bit31 is set, else a packed
    /// zero. Output units (dest_width bits) are packed LSB-first into 32-bit
    /// words; only whole words are stored (a trailing partial word is dropped).
    /// Over-wide units spill into the next packed unit (deliberately not
    /// masked, matching the codec). Returns r0 = src + src_len, r1 = dst +
    /// stored bytes, r2 preserved. src_len 0 / BIOS-region source -> nothing
    /// written, r0 = src.
    pub fn svc_bit_unpack<B: MemBus>(&mut self, bus: &mut B) {
        let src = self.r[0];
        let dst = self.r[1];
        let info = self.r[2];
        let src_len = bus.read16(info, self.r[15], false) as u32;
        if src_len == 0
            || (src & SRC_REGION_MASK) == 0
            || ((src.wrapping_add(src_len)) & SRC_REGION_MASK) == 0
        {
            return; // guard: r0 = src, r1 = dst, r2 preserved
        }
        let sw = bus.read8(info.wrapping_add(2), self.r[15], false);
        let dw = bus.read8(info.wrapping_add(3), self.r[15], false);
        let data_offset = bus.read32(info.wrapping_add(4), self.r[15], false);
        let offset = data_offset & 0x7FFF_FFFF;
        let zero = (data_offset >> 31) & 1;
        let sw32 = sw as u32;
        let dw32 = dw as u32;
        let smask = (1u32).wrapping_shl(sw32) - 1;
        let src_end = src.wrapping_add(src_len);
        let units = 8u32.checked_div(sw32).unwrap_or(0);
        let mut word: u32 = 0;
        let mut bp: u32 = 0;
        let mut sp = src;
        let mut dp = dst;
        while sp < src_end {
            let byte = bus.read8(sp, self.r[15], false) as u32;
            sp = sp.wrapping_add(1);
            for k in 0..units {
                let v = (byte >> (k * sw32)) & smask;
                let o = if v != 0 || zero != 0 {
                    v.wrapping_add(offset)
                } else {
                    0
                };
                word |= o << bp;
                bp += dw32;
                if bp == 32 {
                    bus.write32(dp, word, self.r[15]);
                    dp = dp.wrapping_add(4);
                    word = 0;
                    bp = 0;
                }
            }
        }
        self.r[0] = src_end;
        self.r[1] = dp;
    }

    // ------------------------------------------------------------------
    // SWI 0x07 -- DivArm
    // ------------------------------------------------------------------
    /// Div with the operands exchanged (emibios `div.s` `swi_DivArm`:
    /// `mov r3,r1 / mov r1,r0 / mov r0,r3`, then falls through to Div).
    /// Entry r0 = Divisor, r1 = Number; result registers identical to
    /// SWI 0x06 (r0 = quotient, r1 = remainder, r3 = |quotient|). The
    /// b == 0 "registers unchanged" simplification of `svc_div` applies.
    pub fn svc_div_arm(&mut self) {
        let (num, den) = (self.r[1], self.r[0]); // DivArm swaps relative to Div
        self.r[0] = num;
        self.r[1] = den;
        self.svc_div();
    }

    // ------------------------------------------------------------------
    // SWI 0x08 -- Sqrt
    // ------------------------------------------------------------------
    /// floor(sqrt(r0)) over unsigned 32-bit inputs (emibios `sqrt.s`
    /// Newton iteration). The Zig Sqrt contract pins r0 only ("Only r0 is
    /// a defined output, so r1 and r3 are left as scratch"); the n == 0
    /// path is deterministic in emibios (r0 = 0, r1 = 0, r3 = 1) and is
    /// reproduced here as well.
    pub fn svc_sqrt(&mut self) {
        let n = self.r[0];
        if n == 0 {
            self.r[0] = 0;
            self.r[1] = 0;
            self.r[3] = 1;
            return;
        }
        self.r[0] = isqrt_u32(n);
    }

    // ------------------------------------------------------------------
    // SWI 0x09 -- ArcTan
    // ------------------------------------------------------------------
    /// Signed angle of a Q1.14 ratio (emibios `arc_tan.s`): degree-7
    /// polynomial in a = -((x*x) asr 14), evaluated in Horner form, then
    /// multiplied by x and shifted >> 16. Every step is 32-bit wrapping
    /// with arithmetic shifts, so the port is exact -- including the
    /// out-of-domain breakpoints past |x| > 0x4000. r0 = angle, r1 = a
    /// and r3 = the final Horner accumulator b as residues (emibios
    /// contract); r2 preserved.
    pub fn svc_arc_tan(&mut self) {
        let x = self.r[0] as i32;
        let (angle, a, b) = arctan_poly(x);
        self.r[0] = angle as u32;
        self.r[1] = a as u32;
        self.r[3] = b as u32;
    }

    // ------------------------------------------------------------------
    // SWI 0x0A -- ArcTan2
    // ------------------------------------------------------------------
    /// Full-circle angle of (X, Y) (emibios `arc_tan2.s`): octant
    /// decomposition on top of `arctan_poly`. r0 = angle (0..0xffff; the
    /// X>0 & Y<0 octant returns exactly 0x10000 when t == 0, unmasked),
    /// r3 = 0x170 residue on every path. Per the Zig ArcTan2 contract
    /// only r0 is a defined output; r1/r2 are scratch.
    ///
    /// Octant rules (emibios `arc_tan2.s` header):
    ///   Y == 0 : r0 = X<0 ? 0x8000 : 0          (+X / -X axis, origin)
    ///   X == 0 : r0 = Y<0 ? 0xc000 : 0x4000     (+Y / -Y axis)
    ///   |X|>|Y| (shallow): t = (Y<<14)/X, r0 = ArcTan(t) + {X<0: 0x8000,
    ///                                          X>0 & Y<0: 0x10000}
    ///   else    (steep)  : t = (X<<14)/Y, r0 = (Y<0 ? 0xc000 : 0x4000)
    ///                                          - ArcTan(t)
    /// The |X| vs |Y| compare is on the overflow-abs values (|INT_MIN| =
    /// 0x8000_0000); the exact |X|==|Y| diagonal is shallow except when
    /// both are negative (then steep). The ratio divide truncates toward
    /// zero (Rust `wrapping_div`, INT_MIN/-1 wraps like the sentinel
    /// hardware divide).
    pub fn svc_arc_tan2(&mut self) {
        let x = self.r[0] as i32;
        let y = self.r[1] as i32;
        let angle: i32 = if y == 0 {
            if x < 0 {
                0x8000
            } else {
                0
            }
        } else if x == 0 {
            if y < 0 {
                0xc000
            } else {
                0x4000
            }
        } else {
            let xa = x.unsigned_abs();
            let ya = y.unsigned_abs();
            let shallow = if xa > ya {
                true
            } else if xa < ya {
                false
            } else {
                // diagonal: steep only when both operands are negative
                !((x < 0) && (y < 0))
            };
            if shallow {
                let t = y.wrapping_shl(14).wrapping_div(x);
                let (a, _, _) = arctan_poly(t);
                if x < 0 {
                    a.wrapping_add(0x8000)
                } else if y < 0 {
                    a.wrapping_add(0x10000)
                } else {
                    a
                }
            } else {
                let t = x.wrapping_shl(14).wrapping_div(y);
                let (a, _, _) = arctan_poly(t);
                let base: i32 = if y < 0 { 0xc000 } else { 0x4000 };
                base.wrapping_sub(a)
            }
        };
        self.r[0] = angle as u32;
        self.r[3] = 0x170;
    }

    // ------------------------------------------------------------------
    // Sine LUT (shared by SWI 0x0E / 0x0F)
    // ------------------------------------------------------------------
    // (see SINE_LUT below -- 2.14 fixed point, indexed by theta >> 8)

    // ------------------------------------------------------------------
    // SWI 0x0E -- BgAffineSet
    // ------------------------------------------------------------------
    /// Build `count` background affine matrices (emibios `affine_set.s`
    /// `swi_BGAffineSet`). Entry r0 = src (20 B/slot: s32 cx, s32 cy,
    /// s16 dispx, s16 dispy, s16 sx, s16 sy, u16 theta, u16 pad), r1 =
    /// dst (16 B/slot: s16 Pa, Pb, Pc, Pd, s32 startx, starty), r2 =
    /// count. Return r0/r1 past the last source/dest slot, r3 = last Pa
    /// as residue. Matrix (8.8 outputs, arithmetic >> 14):
    ///   Pa = (sx*cos)>>14   Pb = -((sx*sin)>>14)
    ///   Pc = (sy*sin)>>14   Pd = (sy*cos)>>14
    /// with sin = SINE_LUT[theta>>8], cos = SINE_LUT[(theta>>8+64)&0xff]
    /// (cos(i) = sin(i+64), index masked to 256 entries). The start is
    /// the center minus the matrix applied to the display center, s32
    /// wrapping (not clamp):
    ///   startx = cx - (Pa*dispx + Pb*dispy)
    ///   starty = cy - (Pc*dispx + Pd*dispy)
    /// count == 0 is a no-op that leaves r0/r1/r3 untouched (emibios
    /// `.bg_count0`). Store order per emibios: startx, starty, then
    /// Pa-Pd (observable on the bus when dst overlaps src).
    pub fn svc_bg_affine_set<B: MemBus>(&mut self, bus: &mut B) {
        let count = self.r[2];
        if count == 0 {
            return;
        }
        let pc = self.r[15];
        let mut s = self.r[0];
        let mut d = self.r[1];
        let mut last_pa: i32 = 0;
        for _ in 0..count {
            // Field read order per emibios: theta, then sx, sy.
            let theta_hi = bus.read8(s.wrapping_add(17), pc, false) as u32;
            let sin = SINE_LUT[(theta_hi & 0xff) as usize] as i32;
            let cos = SINE_LUT[((theta_hi + 64) & 0xff) as usize] as i32;
            let sx = bus.read16(s.wrapping_add(12), pc, false) as i16 as i32;
            let sy = bus.read16(s.wrapping_add(14), pc, false) as i16 as i32;
            let pa = sx.wrapping_mul(cos) >> 14;
            let pb = (sx.wrapping_mul(sin) >> 14).wrapping_neg();
            let pc_ = sy.wrapping_mul(sin) >> 14;
            let pd = sy.wrapping_mul(cos) >> 14;
            let cx = bus.read32(s, pc, false) as i32;
            let cy = bus.read32(s.wrapping_add(4), pc, false) as i32;
            let dispx = bus.read16(s.wrapping_add(8), pc, false) as i16 as i32;
            let dispy = bus.read16(s.wrapping_add(10), pc, false) as i16 as i32;
            let startx = cx
                .wrapping_sub(pa.wrapping_mul(dispx))
                .wrapping_sub(pb.wrapping_mul(dispy));
            let starty = cy
                .wrapping_sub(pc_.wrapping_mul(dispx))
                .wrapping_sub(pd.wrapping_mul(dispy));
            bus.write32(d.wrapping_add(8), startx as u32, pc);
            bus.write32(d.wrapping_add(12), starty as u32, pc);
            bus.write16(d, pa as u16, pc);
            bus.write16(d.wrapping_add(2), pb as u16, pc);
            bus.write16(d.wrapping_add(4), pc_ as u16, pc);
            bus.write16(d.wrapping_add(6), pd as u16, pc);
            last_pa = pa;
            s = s.wrapping_add(20);
            d = d.wrapping_add(16);
        }
        self.r[0] = s;
        self.r[1] = d;
        self.r[3] = last_pa as u32;
    }

    // ------------------------------------------------------------------
    // SWI 0x0F -- ObjAffineSet
    // ------------------------------------------------------------------
    /// Build `count` object affine matrices (emibios `affine_set.s`
    /// `swi_ObjAffineSet`). Entry r0 = src (8 B/slot: s16 sx, s16 sy,
    /// u16 theta, u16 pad), r1 = dst (Pa, then Pb/Pc/Pd at +offset,
    /// +2*offset, +3*offset, s16 each), r2 = count, r3 = offset in
    /// bytes between the four params (2 = continuous, 8 = OAM-
    /// interleaved). Return r0 = src + 8*count, r1 = dst +
    /// 4*offset*count; r3 untouched. Matrix identical to BgAffineSet.
    ///
    /// emibios decrements r2 and branches signed (`subs`/`blt`), so
    /// count is interpreted as signed: count >= 1 iterates count
    /// times, count <= 0 is a no-op. Pathological counts with bit 31
    /// set (0x8000_0000..0xFFFF_FFFF) would spin ~2^31+ times on the
    /// hardware; this port treats them as no-ops (documented
    /// divergence, unreachable from sane ROMs).
    pub fn svc_obj_affine_set<B: MemBus>(&mut self, bus: &mut B) {
        let count = self.r[2] as i32;
        if count < 1 {
            return;
        }
        let pc = self.r[15];
        let offset = self.r[3];
        let mut s = self.r[0];
        let mut d = self.r[1];
        for _ in 0..count {
            // Field read order per emibios: theta, then sx, sy.
            let theta_hi = bus.read8(s.wrapping_add(5), pc, false) as u32;
            let sin = SINE_LUT[(theta_hi & 0xff) as usize] as i32;
            let cos = SINE_LUT[((theta_hi + 64) & 0xff) as usize] as i32;
            let sx = bus.read16(s, pc, false) as i16 as i32;
            let sy = bus.read16(s.wrapping_add(2), pc, false) as i16 as i32;
            let pa = sx.wrapping_mul(cos) >> 14;
            let pb = (sx.wrapping_mul(sin) >> 14).wrapping_neg();
            let pc_ = sy.wrapping_mul(sin) >> 14;
            let pd = sy.wrapping_mul(cos) >> 14;
            bus.write16(d, pa as u16, pc);
            d = d.wrapping_add(offset);
            bus.write16(d, pb as u16, pc);
            d = d.wrapping_add(offset);
            bus.write16(d, pc_ as u16, pc);
            d = d.wrapping_add(offset);
            bus.write16(d, pd as u16, pc);
            d = d.wrapping_add(offset);
            s = s.wrapping_add(8);
        }
        self.r[0] = s;
        self.r[1] = d;
        // r3 (offset) untouched per emibios contract.
    }

    // ------------------------------------------------------------------
    // SWI 0x13 -- HuffUnCompReadNormalWrite8bit
    // ------------------------------------------------------------------
    /// Decompresses a Huffman stream with 4-bit or 8-bit symbols. Entry:
    /// r0 = source: 32-bit header (bits 0-3 = symbol bit-width 4/8,
    /// bits 8-31 = size in bytes), then a u8 tree size, the tree, then the
    /// bitstream (32-bit words, MSB = first bit); r1 = destination (32-bit
    /// aligned). Return: r0 = bitstream ptr after the last word read,
    /// r1 = dst + round_up(size, 4), r3 = last word written; size 0 writes
    /// nothing and leaves r0 = src, r3 = the header word. A source in the
    /// BIOS region (SRC_REGION_MASK clear on src+4 or src+4+size) leaves
    /// the destination untouched (r0 = original src, r1/r2/r3 pass through;
    /// the size check runs BEFORE the guard, so a size-0 BIOS-region source
    /// takes the done0 path). Output is written in whole 32-bit words: the
    /// size rounds up to a word and decoding keeps consuming (zero) padding
    /// bits to fill the last word. Tree root at src+5; from a node at
    /// address A with offset field o: child0 = (A & ~1) + 2*o + 2,
    /// child1 = child0 + 1, node bit 7/6 marks child0/child1 as data nodes,
    /// and the bitstream bit selects child0 (0) / child1 (1). Mirrors
    /// emibios `src/swi/decompression/huff.s` (`swi_HuffUnCompReadNormal`)
    /// and the Zig `swi_huff_test.zig` vectors.
    pub fn svc_huff_uncomp<B: MemBus>(&mut self, bus: &mut B) {
        let src = self.r[0];
        let dst = self.r[1];
        let pc = self.r[15];
        // Header + tree-size byte first (huff.s reads both before the size
        // check and the guard).
        let header = bus.read32(src, pc, false);
        let tsz = bus.read8(src.wrapping_add(4), pc, false) as u32;
        let size = header >> 8;
        if size == 0 {
            // done0: r0 = src, r3 = header word; r1 untouched.
            self.r[0] = src;
            self.r[3] = header;
            return;
        }
        // Dual source region guard (src+4 and src+4+size): rejected sources
        // leave r1/r2/r3 unchanged and restore r0 to the ORIGINAL src.
        if (src.wrapping_add(4) & SRC_REGION_MASK) == 0
            || (src.wrapping_add(4).wrapping_add(size) & SRC_REGION_MASK) == 0
        {
            self.r[0] = src;
            return;
        }
        let width = header & 0xF; // 8 (or 4); anything but 4 runs the 8-bit path
        let root = src.wrapping_add(5);
        // Bitstream starts after the tsz byte + the 2*(tsz+1) tree-region
        // bytes (huff.s: add r0, r0, r10, lsl #1 with r0 = src+4).
        let mut bs = src.wrapping_add(4).wrapping_add((tsz + 1) * 2);
        // Symbol count: round_up(size, 4); 4-bit symbols are nibbles, so the
        // count doubles (two symbols per output byte).
        let rounded = (size + 3) & !3u32;
        let remaining = if width == 4 { rounded * 2 } else { rounded };
        let per_word = if width == 4 { 8 } else { 4 }; // symbols per output word
        let out_shift = if width == 4 { 4 } else { 8 }; // pack shift (huff.s uses fixed #4/#8)
        let mut word = bus.read32(bs, pc, false);
        bs = bs.wrapping_add(4);
        let mut bits: u32 = 32; // bits left in `word` (a word = 32 walk steps)
        let mut out: u32 = 0; // accumulator; the top `out_shift` bits get each symbol
        let mut d = dst;
        let mut done: u32 = 0;
        while done < remaining {
            // One tree step per bitstream bit: descend (internal node) or
            // resolve (leaf). The node resets to the root per symbol.
            let mut node = root;
            loop {
                if bits == 0 {
                    word = bus.read32(bs, pc, false);
                    bs = bs.wrapping_add(4);
                    bits = 32;
                }
                let bit = word.wrapping_shr(31); // MSB-first
                word = word.wrapping_shl(1);
                bits -= 1;
                let nb = bus.read8(node, pc, false);
                let o = (nb & 0x3F) as u32;
                // child0 = (node & ~1) + 2*o + 2; the bit selects child0/1.
                let child = (node & !1u32)
                    .wrapping_add(2)
                    .wrapping_add(o * 2)
                    .wrapping_add(bit);
                let leaf = if bit == 0 { nb & 0x80 } else { nb & 0x40 };
                if leaf == 0 {
                    node = child; // internal node: keep walking
                    continue;
                }
                // Leaf: the symbol byte sits at the selected child address.
                let sym = bus.read8(child, pc, false) as u32;
                out = (out >> out_shift) | (sym << (32 - width));
                done += 1;
                if done.is_multiple_of(per_word) && done < remaining {
                    // Mid-word boundary store (huff.s streq at .h8_top).
                    bus.write32(d, out, pc);
                    d = d.wrapping_add(4);
                }
                break;
            }
        }
        // Final word: unconditional store (huff.s .huff_last8/.huff_last4).
        bus.write32(d, out, pc);
        self.r[0] = bs; // bitstream ptr after the last word read
        self.r[1] = dst.wrapping_add(rounded);
        self.r[3] = out;
    }

    // ------------------------------------------------------------------
    // SWI 0x19 -- SoundBias
    // ------------------------------------------------------------------
    /// Ramp the SOUNDBIAS (0x04000088, bias field bits 1-9, bit 0 unused)
    /// toward a target level at two register units per step. Entry: r0 =
    /// target select (0 picks bias target 0x000, nonzero picks 0x200);
    /// r1 = delay count, ignored on GBA. Return: r1 = the final SOUNDBIAS
    /// value; r0/r3 are handler scratch, r2 preserved. Target 0x200 only
    /// ramps up (a start at or above it is left alone, register untouched);
    /// target 0x000 ramps down from any start. Mirrors emibios
    /// `src/swi/audio/sound_bias.s` and the Zig `SoundBias` vectors.
    pub fn svc_sound_bias<B: MemBus>(&mut self, bus: &mut B) {
        const REG_SOUNDBIAS: u32 = 0x0400_0088;
        let pc = self.r[15];
        let mut cur = bus.read16(REG_SOUNDBIAS, pc, false);
        cur &= !1; // clear bit 0 (unused); walk parity preserved
                   // Upper bits kept, field bits 0-9 cleared -- the handler's ceiling
                   // for the down-ramp and the base for the up-ramp target.
        let mut target = (cur >> 10) << 10;
        if self.r[0] != 0 {
            target |= 0x200;
            while cur < target {
                cur = cur.wrapping_add(2);
                bus.write16(REG_SOUNDBIAS, cur, pc);
            }
        } else {
            while cur > target {
                cur = cur.wrapping_sub(2);
                bus.write16(REG_SOUNDBIAS, cur, pc);
            }
        }
        self.r[1] = cur as u32;
    }

    // ------------------------------------------------------------------
    // SWI 0x1F -- MidiKey2Freq
    // ------------------------------------------------------------------
    /// Convert a MIDI key plus fine adjustment (256ths of a semitone) to a
    /// SoundChannel frequency. Entry: r0 = WaveData* (only `freq` at
    /// [r0+4] is read), r1 = MIDI key, r2 = fine adjust. Return: r0 =
    /// frequency (high word of freq * mult); r1/r3 are handler scratch,
    /// r2 and r4-r8 preserved. Keys above 178 clamp to (key = 178,
    /// fine = 255). Equal-tempered ratio table mk_freqtable[n] =
    /// round(2^(n/12) * 2^30), n = 0..12, prescaled per octave; linear
    /// interpolation between semitone n and n+1 (narrow 32-bit product for
    /// octave < 11, wide 64-bit product for octave >= 11). Mirrors emibios
    /// `src/swi/audio/midi_key2freq.s` and the Zig `MidiKey2Freq` vectors.
    pub fn svc_midi_key2_freq<B: MemBus>(&mut self, bus: &mut B) {
        const MK_FREQTABLE: [u32; 13] = [
            1_073_741_824,
            1_137_589_835,
            1_205_234_447,
            1_276_901_417,
            1_352_829_926,
            1_433_273_380,
            1_518_500_250,
            1_608_794_973,
            1_704_458_901,
            1_805_811_301,
            1_913_190_429,
            2_026_954_652,
            2_147_483_648,
        ];
        let pc = self.r[15];
        let freq = bus.read32(self.r[0].wrapping_add(4), pc, false);
        let mut key = self.r[1];
        let mut fine = self.r[2];
        if key > 178 {
            key = 178;
            fine = 255;
        }
        // octave = (key * 5462) >> 16 (the handler's division-by-12 trick;
        // 178 * 5462 = 972236 fits u32); semitone = key - octave * 12.
        let octave = (key * 5462) >> 16;
        let semitone = (key - octave * 12) as usize;
        let t0 = MK_FREQTABLE[semitone];
        let t1 = MK_FREQTABLE[semitone + 1];
        // Prescale: octave <= 13 -> >> (13 - octave); octave 14 -> << 1
        // (key <= 178 caps the octave at 14).
        let (m0, m1) = if octave <= 13 {
            let sh = 13 - octave;
            (t0 >> sh, t1 >> sh)
        } else {
            (t0 << 1, t1 << 1)
        };
        // Linear interpolation between the two prescaled ratios.
        let mult = if fine == 0 {
            m0
        } else {
            let d = m1.wrapping_sub(m0);
            if octave >= 11 {
                // Wide: full 64-bit product, shifted right 8, truncated.
                let prod = (d as u64) * (fine as u64);
                m0.wrapping_add((prod >> 8) as u32)
            } else {
                // Narrow: 32-bit wrapping product (documented precision
                // loss for high octaves is intentional in the handler).
                m0.wrapping_add(d.wrapping_mul(fine) >> 8)
            }
        };
        // Result = high word of the 64-bit freq * mult product.
        let prod = (freq as u64) * (mult as u64);
        self.r[0] = (prod >> 32) as u32;
    }
}

/// Exact floor(sqrt(n)) for u32 -- bit-by-bit restoring square root, the
/// same algorithm the emibios Zig Sqrt suite uses as its reference.
fn isqrt_u32(n: u32) -> u32 {
    let mut root: u32 = 0;
    let mut rem: u32 = n;
    let mut bit: u32 = 1 << 30;
    while bit > rem {
        bit >>= 2;
    }
    while bit != 0 {
        if rem >= root.wrapping_add(bit) {
            rem = rem.wrapping_sub(root.wrapping_add(bit));
            root = (root >> 1).wrapping_add(bit);
        } else {
            root >>= 1;
        }
        bit >>= 2;
    }
    root
}

/// emibios `arc_tan.s` polynomial: returns (angle, a, b) where
///   a     = -((x*x) asr 14)                       (wrapping)
///   b     = Horner(a; 0xa9, 0x390, 0x91c, 0xfb6, 0x16aa, 0x2081,
///                   0x3651, 0xa2f9),  b = ((a*b) asr 14) + c per step
///   angle = (b*x) asr 16                          (wrapping)
/// All products wrap at 32 bits; all shifts are arithmetic (signed).
fn arctan_poly(x: i32) -> (i32, i32, i32) {
    let xx = x.wrapping_mul(x);
    let a = (xx >> 14).wrapping_neg();
    let mut b: i32 = 0xa9;
    for &c in &[0x390, 0x91c, 0xfb6, 0x16aa, 0x2081, 0x3651, 0xa2f9] {
        b = (a.wrapping_mul(b) >> 14).wrapping_add(c);
    }
    let angle = b.wrapping_mul(x) >> 16;
    (angle, a, b)
}

/// emibios/retail BIOS sine LUT: `sine_lut[n] = trunc(16384 * sin(2*pi*n/256))`
/// for n = 0..256, 2.14 fixed point (1.0 = 0x4000), indexed by the high byte
/// of the u16 angle (theta >> 8, low byte ignored); cos(i) = sin(i+64) with the
/// index masked to 256 entries. Generated from the emibios generator formula
/// (`tools/gen/sine_lut.zig`) and verified byte-identical (all 256 entries)
/// against the retail BIOS sine table at offset 0x153C of gba_bios.bin.
pub const SINE_LUT: [i16; 256] = [
    0, 402, 803, 1205, 1605, 2005, 2404, 2801, 3196, 3589, 3980, 4369, 4756, 5139, 5519, 5896,
    6269, 6639, 7005, 7366, 7723, 8075, 8423, 8765, 9102, 9434, 9759, 10079, 10393, 10701, 11002,
    11297, 11585, 11866, 12139, 12406, 12665, 12916, 13159, 13395, 13622, 13842, 14053, 14255,
    14449, 14634, 14810, 14978, 15136, 15286, 15426, 15557, 15678, 15790, 15892, 15985, 16069,
    16142, 16206, 16260, 16305, 16339, 16364, 16379, 16384, 16379, 16364, 16339, 16305, 16260,
    16206, 16142, 16069, 15985, 15892, 15790, 15678, 15557, 15426, 15286, 15136, 14978, 14810,
    14634, 14449, 14255, 14053, 13842, 13622, 13395, 13159, 12916, 12665, 12406, 12139, 11866,
    11585, 11297, 11002, 10701, 10393, 10079, 9759, 9434, 9102, 8765, 8423, 8075, 7723, 7366, 7005,
    6639, 6269, 5896, 5519, 5139, 4756, 4369, 3980, 3589, 3196, 2801, 2404, 2005, 1605, 1205, 803,
    402, 0, -402, -803, -1205, -1605, -2005, -2404, -2801, -3196, -3589, -3980, -4369, -4756,
    -5139, -5519, -5896, -6269, -6639, -7005, -7366, -7723, -8075, -8423, -8765, -9102, -9434,
    -9759, -10079, -10393, -10701, -11002, -11297, -11585, -11866, -12139, -12406, -12665, -12916,
    -13159, -13395, -13622, -13842, -14053, -14255, -14449, -14634, -14810, -14978, -15136, -15286,
    -15426, -15557, -15678, -15790, -15892, -15985, -16069, -16142, -16206, -16260, -16305, -16339,
    -16364, -16379, -16384, -16379, -16364, -16339, -16305, -16260, -16206, -16142, -16069, -15985,
    -15892, -15790, -15678, -15557, -15426, -15286, -15136, -14978, -14810, -14634, -14449, -14255,
    -14053, -13842, -13622, -13395, -13159, -12916, -12665, -12406, -12139, -11866, -11585, -11297,
    -11002, -10701, -10393, -10079, -9759, -9434, -9102, -8765, -8423, -8075, -7723, -7366, -7005,
    -6639, -6269, -5896, -5519, -5139, -4756, -4369, -3980, -3589, -3196, -2801, -2404, -2005,
    -1605, -1205, -803, -402,
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// Minimal byte-addressed bus for service unit tests (little-endian,
    /// no W1C modelling -- a 0 write to IF just stores 0, matching what the
    /// service observes).
    struct TestBus {
        mem: BTreeMap<u32, u8>,
        halt: bool,
    }
    impl TestBus {
        fn new() -> Self {
            Self { mem: BTreeMap::new(), halt: false }
        }
        fn put16(&mut self, addr: u32, v: u16) {
            self.write8(addr, v as u8, 0);
            self.write8(addr + 1, (v >> 8) as u8, 0);
        }
        fn put32(&mut self, addr: u32, v: u32) {
            for i in 0..4 {
                self.mem.insert(addr + i, (v >> (8 * i)) as u8);
            }
        }
        fn get16(&self, addr: u32) -> u16 {
            let lo = self.mem.get(&addr).copied().unwrap_or(0);
            let hi = self.mem.get(&(addr + 1)).copied().unwrap_or(0);
            (lo as u16) | ((hi as u16) << 8)
        }
        fn get32(&self, addr: u32) -> u32 {
            let mut v = 0u32;
            for i in 0..4 {
                v |= (self.mem.get(&(addr + i)).copied().unwrap_or(0) as u32) << (8 * i);
            }
            v
        }
        fn prefill_area(&mut self, addr: u32, n_words: u32) {
            for i in 0..n_words {
                self.put32(addr + 4 * i, 0xDEAD_BEEF);
            }
        }
        fn area_is_zero(&self, addr: u32, n_words: u32) -> bool {
            (0..n_words).all(|i| self.get32(addr + 4 * i) == 0)
        }
    }
    impl MemBus for TestBus {
        fn read32(&mut self, addr: u32, _pc: u32, _trace: bool) -> u32 {
            self.get32(addr)
        }
        fn read16(&mut self, addr: u32, _pc: u32, _trace: bool) -> u16 {
            self.get16(addr)
        }
        fn read8(&mut self, addr: u32, _pc: u32, _trace: bool) -> u8 {
            self.mem.get(&addr).copied().unwrap_or(0)
        }
        fn write32(&mut self, addr: u32, val: u32, _pc: u32) {
            self.put32(addr, val);
        }
        fn write16(&mut self, addr: u32, val: u16, _pc: u32) {
            self.put16(addr, val);
        }
        fn write8(&mut self, addr: u32, val: u8, _pc: u32) {
            self.mem.insert(addr, val);
        }
        fn raise_irq(&mut self, _mask: u16) {}
        fn consume_halt(&mut self) -> bool {
            std::mem::replace(&mut self.halt, false)
        }
    }

    fn cpu_with_r0(r0: u32) -> Cpu {
        let mut cpu = Cpu::new();
        cpu.r[0] = r0;
        cpu.r[15] = 0x0800_0000;
        cpu
    }

    #[test]
    fn register_ram_reset_ff_clears_everything() {
        let mut bus = TestBus::new();
        bus.prefill_area(0x0200_0000, 0x10000); // EWRAM
        bus.prefill_area(0x0500_0000, 0x100); // Palette
        bus.prefill_area(0x0600_0000, 0x6000); // VRAM
        bus.prefill_area(0x0700_0000, 0x100); // OAM
        bus.prefill_area(0x0300_0000, 0x2000); // IWRAM (incl. protected top)
        bus.put16(0x0400_0200, 0x1234); // IE
        bus.put16(0x0400_0208, 0x0080 | 0x1234); // IME
        bus.put16(0x0400_0088, 0xABCD); // SOUNDBIAS
        let mut cpu = cpu_with_r0(0xFF);
        cpu.svc_register_ram_reset(&mut bus);

        // RAM cleared.
        assert!(bus.area_is_zero(0x0200_0000, 0x10000), "EWRAM not cleared");
        assert!(bus.area_is_zero(0x0500_0000, 0x100), "Palette not cleared");
        assert!(bus.area_is_zero(0x0600_0000, 0x6000), "VRAM not cleared");
        assert!(bus.area_is_zero(0x0700_0000, 0x100), "OAM not cleared");
        assert!(bus.area_is_zero(0x0300_0000, 0x1F80), "IWRAM not cleared");
        // Protected top 0x200 bytes of IWRAM survive.
        assert_eq!(bus.get32(0x0300_7E00), 0xDEAD_BEEF, "IWRAM top must survive");
        // IO: DISPCNT blank, IE/IME/WAITCNT zero, BG window identity.
        assert_eq!(bus.get16(0x0400_0000), 0x0080, "DISPCNT must end blanked");
        assert_eq!(bus.get16(0x0400_0200), 0, "IE must be cleared");
        assert_eq!(bus.get16(0x0400_0208), 0, "IME must be cleared");
        assert_eq!(bus.get16(0x0400_0204), 0, "WAITCNT must be cleared");
        assert_eq!(bus.get16(0x0400_0020), 0x0100, "BG2 window base");
        assert_eq!(bus.get16(0x0400_0036), 0x0100, "BG3 window base");
        assert!(bus.area_is_zero(0x0400_00B0, 0x18), "DMA/timer block not cleared");
        // Sound final state: L=0, H=0x000E, X=0 (off), SOUND3CNT_L=0x70.
        assert_eq!(bus.get16(0x0400_0080), 0, "SOUNDCNT_L");
        assert_eq!(bus.get16(0x0400_0082), 0x000E, "SOUNDCNT_H");
        assert_eq!(bus.get16(0x0400_0084), 0, "SOUNDCNT_X must end off");
        assert_eq!(bus.get16(0x0400_0070), 0x70, "SOUND3CNT_L");
        // SOUNDBIAS kept level bits, cleared amplitude-cycle bits.
        assert_eq!(bus.get16(0x0400_0088), 0xABCD & 0x03FF, "SOUNDBIAS RMW");
        // Wave RAM + FIFOs zero.
        for a in (0x0400_0090u32..=0x0400_009Eu32).step_by(2) {
            assert_eq!(bus.get16(a), 0, "wave RAM word");
        }
        assert_eq!(bus.get32(0x0400_00A0), 0, "FIFO A");
        assert_eq!(bus.get32(0x0400_00A4), 0, "FIFO B");
        // SIO: RCNT = 0x8000, joystick block cleared.
        assert_eq!(bus.get32(0x0400_0134), 0x8000, "RCNT");
        assert!(bus.area_is_zero(0x0400_0140, 6), "JOYCNT block");
    }

    #[test]
    fn register_ram_reset_selective_clears_only_flagged_regions() {
        let mut bus = TestBus::new();
        bus.prefill_area(0x0200_0000, 0x10000); // EWRAM (flag bit 0)
        bus.prefill_area(0x0300_0000, 0x2000); // IWRAM (flag bit 1)
        bus.prefill_area(0x0500_0000, 0x100); // Palette -- NOT flagged
        bus.prefill_area(0x0600_0000, 0x6000); // VRAM -- NOT flagged
        bus.put16(0x0400_0200, 0x0001); // IE -- NOT flagged
        let mut cpu = cpu_with_r0(0x03);
        cpu.svc_register_ram_reset(&mut bus);

        assert!(bus.area_is_zero(0x0200_0000, 0x10000), "EWRAM must clear");
        assert!(bus.area_is_zero(0x0300_0000, 0x1F80), "IWRAM must clear");
        assert_eq!(bus.get32(0x0300_7E00), 0xDEAD_BEEF, "IWRAM top survives");
        // Unflagged regions untouched.
        assert_eq!(bus.get32(0x0500_0000), 0xDEAD_BEEF, "Palette must survive");
        assert_eq!(bus.get32(0x0600_0000), 0xDEAD_BEEF, "VRAM must survive");
        assert_eq!(bus.get16(0x0400_0200), 0x0001, "IE must survive");
        // Final DISPCNT blank is unconditional.
        assert_eq!(bus.get16(0x0400_0000), 0x0080, "DISPCNT blank");
    }

    /// Pins from emibios `tests/audio/swi_sound_bias_test.zig`: boot state
    /// leaves SOUNDBIAS (0x04000088) at 0x200 and the twelve commands run
    /// in place (the register persists across calls). The old code ramped
    /// DISPSTAT (0x04000004) instead -- this replays the exact Zig sequence
    /// and checks both the returned r1 and the register itself.
    #[test]
    fn svc_sound_bias_pins() {
        let targets = [0u32, 0, 1, 0, 0xFFFF, 5, 0, 0x10000, 0x80000000, 0, 1, 1];
        let want = [0u32, 0, 0x200, 0, 0x200, 0x200, 0, 0x200, 0x200, 0, 0x200, 0x200];
        let mut bus = TestBus::new();
        bus.put16(0x0400_0088, 0x200); // boot state
        let mut cpu = Cpu::new();
        cpu.r[15] = 0x0800_0000;
        for (i, &tg) in targets.iter().enumerate() {
            cpu.r[0] = tg;
            cpu.r[1] = 4; // delay count, ignored on GBA
            cpu.svc_sound_bias(&mut bus);
            assert_eq!(cpu.r[1], want[i], "case {i}: target {tg:#x}");
            assert_eq!(bus.get16(0x0400_0088), want[i] as u16, "case {i}: register");
        }
    }

    #[test]
    fn halt_and_stop_write_haltcnt() {
        let mut bus = TestBus::new();
        let mut cpu = Cpu::new();
        cpu.svc_halt(&mut bus);
        assert_eq!(bus.mem.get(&0x0400_0301).copied().unwrap(), 0, "Halt: HALTCNT=0");
        let mut bus2 = TestBus::new();
        cpu.svc_stop(&mut bus2);
        assert_eq!(bus2.mem.get(&0x0400_0301).copied().unwrap(), 0x80, "Stop: HALTCNT=0x80");
    }

    #[test]
    fn soft_reset_rom_entry_rebuilds_state() {
        let mut bus = TestBus::new();
        bus.prefill_area(0x0300_7E00, 0x200); // protected IWRAM region
        bus.put16(0x0400_0200, 0xFFFF); // garbage IE
        let mut cpu = Cpu::new();
        cpu.r[0] = 0xAAAA_AAAA;
        cpu.r[12] = 0xBBBB_BBBB;
        cpu.thumb = true; // must end in ARM state
        cpu.set_mode(MODE_USR);
        cpu.svc_soft_reset(&mut bus);

        // Entrypoint 0x08000000 (flag byte 0 at 0x03FFFFFA).
        assert_eq!(cpu.r[15], 0x0800_0008, "fetch resumes at 0x08000000");
        assert!(!cpu.thumb, "ARM state after soft reset");
        assert!(cpu.cpsr & (1 << 24) == 0, "T bit clear");
        assert!(cpu.cpsr & (1 << 7) == 0, "I mask clear");
        // r0-r12 zeroed.
        for i in 0..13 {
            assert_eq!(cpu.r[i], 0, "r{} must be zero", i);
        }
        // Stacks reset (SVC/IRQ/SYS banks).
        assert_eq!(cpu.sp_bank[Cpu::bank_idx(MODE_SVC)], 0x0300_7FE0);
        assert_eq!(cpu.r14_bank[Cpu::bank_idx(MODE_SVC)], 0);
        assert_eq!(cpu.spsr_bank[Cpu::bank_idx(MODE_SVC)], 0);
        assert_eq!(cpu.sp_bank[Cpu::bank_idx(MODE_IRQ)], 0x0300_7FA0);
        assert_eq!(cpu.r14_bank[Cpu::bank_idx(MODE_IRQ)], 0);
        assert_eq!(cpu.sp_bank[Cpu::bank_idx(MODE_USR)], 0x0300_7F00);
        assert_eq!(cpu.r[13], 0x0300_7F00, "current SP");
        // Protected IWRAM region cleared.
        assert!(bus.area_is_zero(0x0300_7E00, 0x200 / 4), "IWRAM top cleared");
    }

    #[test]
    fn soft_reset_ram_entry_when_flag_nonzero() {
        let mut bus = TestBus::new();
        bus.write8(0x03FF_FFFA, 0x02, 0); // nonzero flag -> RAM entrypoint
        let mut cpu = Cpu::new();
        cpu.svc_soft_reset(&mut bus);
        assert_eq!(cpu.r[15], 0x0200_0008, "fetch resumes at 0x02000000");
        assert!(!cpu.thumb, "ARM state");
    }

    #[test]
    fn svc_call_routes_the_four_services() {
        // 0x01 RegisterRamReset clears EWRAM via the dispatcher.
        let mut bus = TestBus::new();
        bus.prefill_area(0x0200_0000, 0x10000);
        let mut cpu = cpu_with_r0(0x01); // EWRAM flag only
        cpu.svc_call(0x01, &mut bus);
        assert!(bus.area_is_zero(0x0200_0000, 0x10000), "svc_call 0x01");
        // 0x02 Halt writes HALTCNT=0.
        let mut bus2 = TestBus::new();
        let mut cpu2 = Cpu::new();
        cpu2.svc_call(0x02, &mut bus2);
        assert_eq!(bus2.mem.get(&0x0400_0301).copied().unwrap(), 0);
        // 0x03 Stop writes HALTCNT=0x80.
        let mut bus3 = TestBus::new();
        cpu2.svc_call(0x03, &mut bus3);
        assert_eq!(bus3.mem.get(&0x0400_0301).copied().unwrap(), 0x80);
    }
}
