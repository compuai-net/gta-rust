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
use crate::cpu::Cpu;

/// Source-region guard mask (GBATEK / emibios `SRC_REGION_MASK`): a source
/// address with no bit set here lies in the BIOS region, so copy/fill and
/// decompression services skip the transfer and leave the destination intact.
const SRC_REGION_MASK: u32 = 0x0E00_0000;

impl Cpu {
    /// Route a native SWI by number. Unknown numbers are a documented no-op
    /// (the BIOS-less bridge only covers the services a ROM actually calls;
    /// see docs/swi-gap-report.md).
    pub fn svc_call<B: MemBus>(&mut self, num: u8, bus: &mut B) {
        match num {
            0x06 => self.svc_div(),
            0x0B => self.svc_cpu_set(bus),
            0x0C => self.svc_cpu_fast_set(bus),
            0x0D => self.svc_get_bios_checksum(),
            _ => {} // unimplemented SWI: no-op
        }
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
            self.r[3] = bus.read32(dst.wrapping_add(bytes).wrapping_sub(32).wrapping_add(4), self.r[15], false);
        }
    }
}
