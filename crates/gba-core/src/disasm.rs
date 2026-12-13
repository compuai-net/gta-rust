//! Lightweight, self-contained ARM / THUMB(16) disassembler for the GBA
//! step-debugger (`examples/stepdbg.rs`).
//!
//! Design goal: reproduce **capstone** text for every ARMv4T encoding a GBA
//! program can execute, validated against a keystone->capstone corpus
//! (see `docs`/cross-check). Field layouts mirror `cpu.rs` (itself verified
//! against the C++ reference and real ROMs); naming/formatting mirrors
//! capstone 5.x:
//!   * register aliases r9..r15 -> sb, sl, fp, ip, sp, lr, pc
//!   * immediates: `<10` decimal, else `{:#x}` (u32 view)
//!   * branch operands are `target - instruction_addr`
//!   * block lists expand to single registers (`r1, r2, r3`)
//!
//! THUMB-2 (T32) does not exist on the GBA (ARMv4T); those halfword prefixes
//! are reported as `(t32 ..)` stubs. Genuinely-undefined words fall back to
//! `(unk ..)`. Edge cases absent from the corpus (e.g. EA/ED block types,
//! ROR#0 operand shifts, S-flag on MOV-register-shift) are best-effort and
//! documented inline.

/// capstone register aliases (r9..r15 are NOT plain r9..r15).
const REGS: [&str; 16] = [
    "r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "sb", "sl", "fp",
    "ip", "sp", "lr", "pc",
];

#[inline]
fn reg(i: u32) -> &'static str {
    REGS[(i & 15) as usize]
}

/// capstone immediate: `<10` decimal, else `{:#x}`.
fn fmt_imm(v: u32) -> String {
    if v < 10 {
        format!("{}", v)
    } else {
        format!("{:#x}", v)
    }
}

/// capstone branch offset (can be negative -> u32 hex view).
fn fmt_off(v: i32) -> String {
    if v >= 0 && (v as u32) < 10 {
        format!("{}", v)
    } else {
        format!("{:#x}", v as u32)
    }
}

/// rotate-right 32-bit; n in 0..=31 (n==0 -> v).
#[inline]
fn ror32(v: u32, n: u32) -> u32 {
    let n = n & 31;
    if n == 0 {
        v
    } else {
        (v >> n) | (v << (32 - n))
    }
}

/// sign-extend the low `bits` of `val`.
#[inline]
fn sign_ext(val: i64, bits: u32) -> i64 {
    let m = 1i64 << (bits - 1);
    (val & (m - 1)) - (val & m)
}

/// condition suffix: cond 14 (al) -> "" else the 2-letter code.
const COND: [&str; 16] = [
    "eq", "ne", "hs", "lo", "mi", "pl", "vs", "vc", "hi", "ls", "ge", "lt",
    "gt", "le", "", "",
];
#[inline]
fn cs(cond: u32) -> &'static str {
    COND[(cond & 0xF) as usize]
}

/// expand a 16-bit register list to `r1, r2, r3` (ascending).
fn fmt_list(mask: u32) -> String {
    let mut out = String::new();
    for i in 0..16u32 {
        if mask & (1 << i) != 0 {
            if !out.is_empty() {
                out.push_str(", ");
            }
            out.push_str(reg(i));
        }
    }
    out
}

// ============================== ARM (32-bit) ===============================
/// Disassemble one ARM word at `addr`. Dispatch mirrors `cpu.rs` step_arm so
/// every encoding the emulator can execute is named the way capstone names it.
pub fn arm_disasm(addr: u32, w: u32) -> String {
    let cond = (w >> 28) & 0xF;
    let c = cs(cond);
    let b7_4 = (w >> 4) & 0xF;

    // --- canonical ARM "nop" (MSR hint) --------------------------------
    if w == 0xe320f000 {
        return "nop".to_string();
    }

    // --- 1) multiply: b27_24==0 && b7_4==9 ----------------------------
    // bits[23:20] select the op. ARMv4T: 0000/0001=MUL(MULS), 0010/0011=MLA
    // (MLAS), 1000..1111=UMULL/UMLAL/SMULL/SMLAL (bit22 U/S, bit21 ULL/UAL);
    // 0100..0111 reserved. Layout: MUL Rd=b19_16 Rn=b3_0 Rm=b11_8; MLA
    // Rdn=b19_16 Rn=b3_0 Rm=b11_8 Ra=b15_12; 64-bit RdLo=b15_12 RdHi=b19_16
    // Rn=b3_0 Rm=b11_8. Mnemonic order <op><S><cond> (cond last).
    if (w >> 24) & 0xF == 0 && b7_4 == 9 {
        let op = (w >> 20) & 0xF; // bits 23:20
        let s = if op & 1 == 1 { "s" } else { "" };
        let rn = w & 0xF; // bits 3:0
        let rm = (w >> 8) & 0xF; // bits 11:8
        let hi = (w >> 16) & 0xF; // bits 19:16
        let lo = (w >> 12) & 0xF; // bits 15:12
        if op < 4 {
            if op & 0x2 == 0 {
                return format!("mul{}{} {}, {}, {}", s, c, reg(hi), reg(rn), reg(rm));
            }
            return format!("mla{}{} {}, {}, {}, {}", s, c, reg(hi), reg(rn), reg(rm), reg(lo));
        }
        if op < 8 {
            return format!("(unk mul {:04b})", op);
        }
        let signed = op & 0x4 != 0;
        let long = op & 0x2 != 0;
        let mn = match (signed, long) {
            (false, false) => "umull",
            (false, true) => "umlal",
            (true, false) => "smull",
            (true, true) => "smlal",
        };
        return format!("{}{}{} {}, {}, {}, {}", mn, s, c, reg(lo), reg(hi), reg(rn), reg(rm));
    }

    // --- 2) block transfer: (w>>25)&7==4 ------------------------------
    if (w >> 25) & 7 == 4 {
        let p = (w >> 24) & 1;
        let u = (w >> 23) & 1;
        let wb = (w >> 21) & 1;
        let load = (w >> 20) & 1;
        let rn = (w >> 16) & 0xF;
        let list = w & 0xFFFF;
        if rn == 13 && wb == 1 {
            // pop / push shorthand
            if load == 1 {
                return format!("pop {{{}}}", fmt_list(list));
            }
            return format!("push {{{}}}", fmt_list(list));
        }
        let suffix = match (p, u) {
            (0, 1) => "",          // IA -> ldm/stm
            (1, 0) => "db",        // DB -> ldmdb/stmdb
            (0, 0) => "da",        // (rare, best-effort)
            _ => "ed",             // (rare, best-effort)
        };
        let base = if load == 1 { "ldm" } else { "stm" };
        let wbmark = if wb == 1 { "!" } else { "" };
        return format!("{}{}{} {}{}, {{{}}}", base, suffix, c, reg(rn), wbmark, fmt_list(list))
    }
    // --- 3) single transfer: (w>>26)&3==1 (word/byte) -----------------
    else if (w >> 26) & 3 == 1 {
        let p = (w >> 24) & 1;
        let u = (w >> 23) & 1;
        let b = (w >> 22) & 1;
        let wb = (w >> 21) & 1;
        let l = (w >> 20) & 1;
        let rn = (w >> 16) & 0xF;
        let rt = (w >> 12) & 0xF;
        let s = if b == 1 {
            if l == 1 { "ldrb" } else { "strb" }
        } else if l == 1 {
            "ldr"
        } else {
            "str"
        };
        if (w >> 25) & 1 == 1 {
            // register offset: Rm=[3:0], shift ty=[6:5], amt=[11:7]
            let rm = w & 0xF;
            let ty = (w >> 5) & 3;
            let amt = (w >> 7) & 0x1F;
            let shift = if ty == 0 && amt == 0 {
                String::new()
            } else {
                format!(", {} #{}", shift_name(ty), fmt_imm(amt))
            };
            let sign = if u == 1 { "" } else { "-" };
            return format!("{}{} {}, [{}, {}{}{}]", s, c, reg(rt), reg(rn), sign, reg(rm), shift)
        } else {
            // immediate offset: imm12=[11:0], U gives sign. capstone order:
            // pre-index [rn, #-off](wb !), post-index [rn], #-off.
            let off = w & 0xFFF;
            let sign = if u == 1 { "" } else { "-" };
            let offstr = format!("#{}{}", sign, fmt_imm(off));
            if p == 1 && wb == 0 && off == 0 {
                return format!("{}{} {}, [{}]", s, c, reg(rt), reg(rn))
            } else if p == 1 {
                let wm = if wb == 1 { "!" } else { "" };
                return format!("{}{} {}, [{}, {}]{}", s, c, reg(rt), reg(rn), offstr, wm)
            } else {
                return format!("{}{} {}, [{}], {}", s, c, reg(rt), reg(rn), offstr)
            }
        }
    }
    // --- 4) halfword / signed single, IMMEDIATE offset ----------------
    // bits[27:25]==000, bit22=1, b7_4 in {B,D,F}; offset = imm4H:imm4L (0..255)
    else if (w >> 25) & 7 == 0 && (w >> 22) & 1 == 1 && matches!(b7_4, 0xB | 0xD | 0xF) {
        let p = (w >> 24) & 1;
        let u = (w >> 23) & 1;
        let wb = (w >> 21) & 1;
        let l = (w >> 20) & 1;
        let rn = (w >> 16) & 0xF;
        let rt = (w >> 12) & 0xF;
        let off = ((w >> 8) & 0xF) * 16 + (w & 0xF);
        let s = if l == 1 {
            match b7_4 {
                0xB => "ldrh",
                0xD => "ldrsb",
                _ => "ldrsh",
            }
        } else if b7_4 == 0xB {
            "strh"
        } else {
            "(unk)"
        };
        let sign = if u == 1 { "" } else { "-" };
        let offstr = format!("#{}{}", sign, fmt_imm(off));
        if p == 1 && wb == 0 && off == 0 {
            return format!("{}{} {}, [{}]", s, c, reg(rt), reg(rn))
        } else if p == 1 {
            let wm = if wb == 1 { "!" } else { "" };
            return format!("{}{} {}, [{}, {}]{}", s, c, reg(rt), reg(rn), offstr, wm)
        } else {
            return format!("{}{} {}, [{}], {}", s, c, reg(rt), reg(rn), offstr)
        }
    }
    // --- 5) B / BL: b27_24 in {A, B} ----------------------------------
    else if matches!((w >> 24) & 0xF, 0xA | 0xB) {
        let link = (w >> 24) & 0xF;
        let off = sign_ext(((w & 0x00FF_FFFF) as i64) << 2, 26);
        let target = (addr as i64) + 8 + off; // absolute target (capstone renders #target)
        let mn = if link == 0xB { "bl" } else { "b" };
        return format!("{}{} #{}", mn, c, fmt_off(target as i32))
    }
    // --- 6) SWI: b27_24==0xF ------------------------------------------
    else if (w >> 24) & 0xF == 0xF {
        return format!("svc #{}", fmt_imm(w & 0x00FF_FFFF))
    }
    // --- 7) misc / halfword-reg: b27_24==1 ----------------------------
    else if (w >> 24) & 0xF == 1 {
        if w & 0x0FFF_FFF0 == 0x012F_FF10 {
            return format!("bx{} {}", c, reg(w & 0xF));
        }
        if w & 0x0FFF_FFF0 == 0x012F_FF30 {
            return format!("blx{} {}", c, reg(w & 0xF));
        }
        if b7_4 == 9 {
            // SWP / SWPB: Rd=[15:12], Rn=[19:16], Rm=[3:0], B=bit22
            let rd = (w >> 12) & 0xF;
            let rn = (w >> 16) & 0xF;
            let rm = w & 0xF;
            let mn = if (w >> 22) & 1 == 1 { "swpb" } else { "swp" };
            return format!("{}{} {}, {}, [{}]", mn, c, reg(rd), reg(rm), reg(rn));
        }
        if (w >> 22) & 1 == 0 && matches!(b7_4, 0xB | 0xD | 0xF) {
            // halfword / signed single, REGISTER offset: U=bit23, L=bit20
            let u = (w >> 23) & 1;
            let l = (w >> 20) & 1;
            let rn = (w >> 16) & 0xF;
            let rt = (w >> 12) & 0xF;
            let rm = w & 0xF;
            let s = if l == 1 {
                match b7_4 {
                    0xB => "ldrh",
                    0xD => "ldrsb",
                    _ => "ldrsh",
                }
            } else if b7_4 == 0xB {
                "strh"
            } else {
                "(unk)"
            };
            let sign = if u == 1 { "" } else { "-" };
            return format!("{}{} {}, [{}, {}{}]", s, c, reg(rt), reg(rn), sign, reg(rm));
        }
        // MRS Rd, apsr/spsr
        if (w >> 23) & 1 == 0
            && (w >> 21) & 1 == 0
            && (w >> 20) & 1 == 0
            && ((w >> 16) & 0xF) == 0xF
            && ((w >> 4) & 0xFF) == 0
        {
            let rd = (w >> 12) & 0xF;
            let psr = if (w >> 22) & 1 == 1 { "spsr" } else { "apsr" };
            return format!("mrs{} {}, {}", c, reg(rd), psr);
        }
        // MSR (register): mask=[19:16], Rm=[3:0], bit22 selects spsr
        if (w >> 23) & 1 == 0
            && (w >> 21) & 1 == 1
            && (w >> 20) & 1 == 0
            && ((w >> 12) & 0xF) == 0xF
            && ((w >> 4) & 0xFF) == 0
        {
            let rm = w & 0xF;
            let mask = (w >> 16) & 0xF;
            let psr = if (w >> 22) & 1 == 1 { "spsr" } else { "cpsr" };
            let mut suf = String::new();
            if mask & 8 != 0 { suf.push('f'); }
            if mask & 4 != 0 { suf.push('s'); }
            if mask & 2 != 0 { suf.push('x'); }
            if mask & 1 != 0 { suf.push('c'); }
            let field = if suf.is_empty() {
                psr.to_string()
            } else {
                format!("{}_{}", psr, suf)
            };
            return format!("msr{} {}, {}", c, field, reg(rm));
        }
        // else: register data-processing with b27_24==1 (e.g. mov r0, r1)
        return arm_data_processing(w, cond, c);
    }
    // --- 8) everything else: data-processing --------------------------
    arm_data_processing(w, cond, c)
}

/// ARM data-processing (immediate + register). Reached from the arm_disasm
/// fall-through for b27_24 in any value not handled above (and the b27_24==1
/// misc fall-through). Discriminators mirror `cpu.rs`.
fn arm_data_processing(w: u32, _cond: u32, c: &'static str) -> String {
    let i = (w >> 25) & 1;
    let op = (w >> 21) & 0xF;
    let s = (w >> 20) & 1;
    let rn = (w >> 16) & 0xF;
    let rd = (w >> 12) & 0xF;

    // MSR (immediate): I=1 && op=9(TEQ) && Rd=0xF is the discriminator the
    // emulator/assembler use; a real TEQ never carries Rd=0xF.
    if i == 1 && op == 9 && rd == 0xF {
        let mask = (w >> 16) & 0xF;
        let imm = w & 0xFF;
        let psr = if (w >> 22) & 1 == 1 { "spsr" } else { "cpsr" };
        let mut suf = String::new();
        if mask & 8 != 0 { suf.push('f'); }
        if mask & 4 != 0 { suf.push('s'); }
        if mask & 2 != 0 { suf.push('x'); }
        if mask & 1 != 0 { suf.push('c'); }
        let field = if suf.is_empty() {
            psr.to_string()
        } else {
            format!("{}_{}", psr, suf)
        };
        return format!("msr{} {}, #{}", c, field, fmt_imm(imm));
    }

    let base = DP_BASE[op as usize];

    if i == 1 {
        // ----- immediate operand: rot=[11:8], imm8=[7:0], val=ror(imm8, rot*2)
        let rot = (w >> 8) & 0xF;
        let imm = ror32(w & 0xFF, rot * 2);
        if matches!(op, 8 | 9 | 10 | 11) {
            // compare (tst/teq/cmp/cmn): no Rd, no S
            format!("{}{} {}, #{}", base, c, reg(rn), fmt_imm(imm))
        } else if matches!(op, 13 | 15) {
            // MOV / MVN immediate: Rd, imm (Rn unused)
            let sfx = if s == 1 { "s" } else { "" };
            format!("{}{}{} {}, #{}", base, c, sfx, reg(rd), fmt_imm(imm))
        } else {
            // 3-operand: Rd, Rn, imm
            let sfx = if s == 1 { "s" } else { "" };
            format!("{}{}{} {}, {}, #{}", base, c, sfx, reg(rd), reg(rn), fmt_imm(imm))
        }
    } else {
        // ----- register operand: Rm=[3:0]; bit4 selects reg-specified shift
        let rm = w & 0xF;
        let ty = (w >> 5) & 3;
        let reg_shift = (w >> 4) & 1;
        let rs = (w >> 8) & 0xF;
        let amt = (w >> 7) & 0x1F;
        let sfx = if s == 1 { "s" } else { "" };

        if matches!(op, 8 | 9 | 10 | 11) {
            // compare (tst/teq/cmp/cmn): Rn, Rm[, shift]
            let shift = if reg_shift == 1 {
                format!(", {} r{}", shift_name(ty), rs)
            } else if ty == 0 && amt == 0 {
                String::new()
            } else {
                format!(", {} #{}", shift_name(ty), fmt_imm(amt))
            };
            return format!("{}{} {}, {}{}", base, c, reg(rn), reg(rm), shift);
        }

        if op == 13 {
            // MOV register: an immediate shift folds into the mnemonic
            if reg_shift == 1 {
                // register-specified shift (rare on GBA): not folded
                return format!("mov{} {}, {}, {} r{}", c, reg(rd), reg(rm), shift_name(ty), rs);
            }
            return match (ty, amt) {
                (0, 0) => format!("mov{} {}, {}", c, reg(rd), reg(rm)),
                (0, a) => format!("lsl{} {}, {}, #{}", c, reg(rd), reg(rm), fmt_imm(a)),
                (1, a) => format!("lsr{} {}, {}, #{}", c, reg(rd), reg(rm), fmt_imm(a)),
                (2, a) => format!("asr{} {}, {}, #{}", c, reg(rd), reg(rm), fmt_imm(a)),
                (3, a) if a > 0 => format!("ror{} {}, {}, #{}", c, reg(rd), reg(rm), fmt_imm(a)),
                (3, 0) => format!("rrx{} {}, {}", c, reg(rd), reg(rm)),
                _ => format!("mov{} {}, {}, #{}", c, reg(rd), reg(rm), fmt_imm(amt)),
            };
        }

        if op == 15 {
            // MVN register: Rd, Rm[, shift] (2 operands)
            let shift = if reg_shift == 1 {
                format!(", {} r{}", shift_name(ty), rs)
            } else if ty == 0 && amt == 0 {
                String::new()
            } else {
                format!(", {} #{}", shift_name(ty), fmt_imm(amt))
            };
            return format!("{}{}{} {}, {}{}", base, c, sfx, reg(rd), reg(rm), shift);
        }

        // and/eor/sub/rsb/add/adc/sbc/rsc/orr/bic: Rd, Rn, Rm[, shift]
        let shift = if reg_shift == 1 {
            format!(", {} r{}", shift_name(ty), rs)
        } else if ty == 0 && amt == 0 {
            String::new()
        } else {
            format!(", {} #{}", shift_name(ty), fmt_imm(amt))
        };
        format!("{}{}{} {}, {}, {}{}", base, c, sfx, reg(rd), reg(rn), reg(rm), shift)
    }
}

// ====================== shared decoding tables ============================
/// ARM data-processing mnemonic by op = bits[24:21].
const DP_BASE: [&str; 16] = [
    "and", "eor", "sub", "rsb", "add", "adc", "sbc", "rsc", "tst", "teq",
    "cmp", "cmn", "orr", "mov", "bic", "mvn",
];

/// THUMB 0x4000-0x43FF misc ops by op = bits[9:6] (Thumb-1 always sets flags).
const TH_HIGH: [&str; 16] = [
    "ands", "eors", "lsls", "lsrs", "asrs", "adcs", "sbcs", "rors", "tst",
    "rsbs", "cmp", "cmn", "orrs", "muls", "bics", "mvns",
];

/// THUMB LDR/STR [Rn, Rm] by op = bits[11:9] (keystone-verified: 0=str,
/// 1=strh, 2=strb, 3=ldrsb, 4=ldr, 5=ldrh, 6=ldrb, 7=ldrsh).
const TH_LDR: [&str; 8] = [
    "str", "strh", "strb", "ldrsb", "ldr", "ldrh", "ldrb", "ldrsh",
];

/// barrel-shift type name (0=lsl 1=lsr 2=asr 3=ror).
#[inline]
fn shift_name(ty: u32) -> &'static str {
    match ty & 3 {
        0 => "lsl",
        1 => "lsr",
        2 => "asr",
        _ => "ror",
    }
}

// ============================== THUMB (16-bit) =============================
/// Disassemble one THUMB halfword at `addr` (`hw2` = following halfword, used
/// only for the 32-bit BL/BLX-im). Field extraction mirrors `cpu.rs`
/// step_thumb; naming/formatting mirrors capstone 5.x. THUMB-2 prefixes that
/// the GBA (ARMv4T) cannot execute fall back to `(nop)`/`(unk ..)`.
pub fn thumb_disasm(addr: u32, hw: u32, hw2: u32) -> String {
    let hw = hw & 0xFFFF;
    let hw2 = hw2 & 0xFFFF;
    let op11 = hw >> 11;
    let pc_base = addr.wrapping_add(4); // real Thumb PC = addr + 4

    // --- MOV/CMP/ADD/SUB imm8 (op11 4..7) ------------------------------
    if (hw & 0xF800) == 0x2000 {
        return format!("movs {}, #{}", reg((hw >> 8) & 7), fmt_imm(hw & 0xFF));
    }
    if (hw & 0xF800) == 0x2800 {
        return format!("cmp {}, #{}", reg((hw >> 8) & 7), fmt_imm(hw & 0xFF));
    }
    if (hw & 0xF800) == 0x3000 {
        return format!("adds {}, #{}", reg((hw >> 8) & 7), fmt_imm(hw & 0xFF));
    }
    if (hw & 0xF800) == 0x3800 {
        return format!("subs {}, #{}", reg((hw >> 8) & 7), fmt_imm(hw & 0xFF));
    }
    // --- LSL/LSR/ASR imm5 (op11 0..2) ----------------------------------
    if op11 <= 2 {
        let ty = op11;
        let imm5 = (hw >> 6) & 0x1F;
        let rm = (hw >> 3) & 7;
        let rd = hw & 7;
        if ty == 0 && imm5 == 0 {
            return format!("movs {}, {}", reg(rd), reg(rm)); // LSL #0 == MOV
        }
        let amt = if imm5 == 0 { 32 } else { imm5 }; // LSR/ASR #0 -> 32
        let mn = match ty {
            0 => "lsls",
            1 => "lsrs",
            _ => "asrs",
        };
        return format!("{} {}, {}, #{}", mn, reg(rd), reg(rm), fmt_imm(amt));
    }
    // --- ADD/SUB reg+imm3 (0x1800) -------------------------------------
    if (hw & 0xF800) == 0x1800 {
        let sub = (hw & 0x0200) != 0;
        let imm = (hw & 0x0400) != 0;
        let field = (hw >> 6) & 7;
        let rn = (hw >> 3) & 7;
        let rd = hw & 7;
        let mn = if sub { "subs" } else { "adds" };
        let third = if imm {
            format!("#{}", fmt_imm(field))
        } else {
            reg(field).to_string()
        };
        return format!("{} {}, {}, {}", mn, reg(rd), reg(rn), third);
    }
    // --- 0x4000-0x47FF (op11 == 8) -------------------------------------
    if op11 == 8 {
        if hw < 0x4400 {
            let op = (hw >> 6) & 0xF;
            let rm = (hw >> 3) & 7;
            let rdn = hw & 7;
            return match op {
                8 => format!("tst {}, {}", reg(rdn), reg(rm)),
                9 => format!("rsbs {}, {}, #0", reg(rdn), reg(rm)),
                10 => format!("cmp {}, {}", reg(rdn), reg(rm)),
                11 => format!("cmn {}, {}", reg(rdn), reg(rm)),
                13 => format!("muls {}, {}, {}", reg(rdn), reg(rm), reg(rdn)),
                _ => format!("{} {}, {}", TH_HIGH[op as usize], reg(rdn), reg(rm)),
            };
        }
        if (hw >> 8) == 0x44 {
            let rm = (hw >> 3) & 0xF;
            let rd = (hw & 7) + (((hw >> 7) & 1) << 3);
            return format!("add {}, {}", reg(rd), reg(rm));
        }
        if (hw >> 8) == 0x45 {
            let rm = (hw >> 3) & 0xF;
            let rn = (hw & 7) + (((hw >> 7) & 1) << 3);
            return format!("cmp {}, {}", reg(rn), reg(rm));
        }
        if (hw >> 8) == 0x46 {
            let rm = ((hw >> 3) & 7) + (((hw >> 6) & 1) << 3);
            let rd = (hw & 7) + (((hw >> 7) & 1) << 3);
            return format!("mov {}, {}", reg(rd), reg(rm));
        }
        if (hw >> 8) == 0x47 {
            let rm = (hw >> 3) & 0xF;
            if (hw >> 7) & 1 == 0 {
                return format!("bx {}", reg(rm));
            }
            return format!("blx {}", reg(rm));
        }
        return "(unk 0x4000-family)".to_string();
    }
    // --- LDR literal [PC, #imm8*4] (0x4800) ----------------------------
    if (hw & 0xF800) == 0x4800 {
        let rt = (hw >> 8) & 7;
        return format!("ldr {}, [pc, #{}]", reg(rt), fmt_imm((hw & 0xFF) * 4));
    }
    // --- LDR/STR [Rn, Rm] (op11 0xA/0xB) -------------------------------
    if op11 == 0xA || op11 == 0xB {
        let op = (hw >> 9) & 7;
        let rm = (hw >> 6) & 7;
        let rn = (hw >> 3) & 7;
        let rt = hw & 7;
        return format!(
            "{} {}, [{}, {}]",
            TH_LDR[op as usize],
            reg(rt),
            reg(rn),
            reg(rm)
        );
    }
    // --- LDR/STR [Rn, #imm5] (op11 0xC..0x11) --------------------------
    if (0xC..=0x11).contains(&op11) {
        let imm5 = (hw >> 6) & 0x1F;
        let rn = (hw >> 3) & 7;
        let rt = hw & 7;
        let kind = op11 >> 1; // 6 word, 7 byte, 8 half
        let scale = match kind {
            6 => 4u32,
            7 => 1u32,
            _ => 2u32,
        };
        let is_load = (op11 & 1) != 0;
        let (ld, st) = match kind {
            6 => ("ldr", "str"),
            7 => ("ldrb", "strb"),
            _ => ("ldrh", "strh"),
        };
        let name = if is_load { ld } else { st };
        let off = imm5 * scale;
        if off == 0 {
            return format!("{} {}, [{}]", name, reg(rt), reg(rn));
        }
        return format!("{} {}, [{}, #{}]", name, reg(rt), reg(rn), fmt_imm(off));
    }
    // --- LDR/STR [SP, #imm8*4] (0x9000/0x9800) -------------------------
    if (hw & 0xF800) == 0x9000 || (hw & 0xF800) == 0x9800 {
        let rt = (hw >> 8) & 7;
        let is_load = (hw & 0x0800) != 0;
        let name = if is_load { "ldr" } else { "str" };
        return format!("{} {}, [sp, #{}]", name, reg(rt), fmt_imm((hw & 0xFF) * 4));
    }
    // --- ADR (0xA000) / ADD Rd,SP (0xA800) -----------------------------
    if op11 == 0x14 {
        return format!("adr {}, #{}", reg((hw >> 8) & 7), fmt_imm((hw & 0xFF) * 4));
    }
    if op11 == 0x15 {
        return format!("add {}, sp, #{}", reg((hw >> 8) & 7), fmt_imm((hw & 0xFF) * 4));
    }
    // --- ADD/SUB SP (0xB000) + PUSH (0xB400/0xB500) (op11 0x16) --------
    if op11 == 0x16 {
        let hi = (hw >> 8) & 0xFF;
        if hi == 0xB0 {
            let sub = (hw >> 7) & 1 != 0;
            let name = if sub { "sub" } else { "add" };
            return format!("{} sp, #{}", name, fmt_imm((hw & 0x7F) * 4));
        }
        if hi == 0xB4 || hi == 0xB5 {
            let m = (hw >> 8) & 1 != 0;
            let rlist = hw & 0xFF;
            if rlist == 0 && !m {
                return "(nop)".to_string(); // push {}: emulator no-op
            }
            let mut s = fmt_list(rlist);
            if m {
                if s.is_empty() {
                    s = "lr".to_string();
                } else {
                    s.push_str(", lr");
                }
            }
            return format!("push {{{}}}", s);
        }
        return "(nop)".to_string(); // 0xB1-0xB3/0xB6-0xB7: Thumb-2-only/undef
    }
    // --- POP (0xBC00/0xBD00) (op11 0x17) --------------------------------
    if op11 == 0x17 {
        let hi = (hw >> 8) & 0xFF;
        if hi == 0xBF {
            return "nop".to_string();
        }
        if hi != 0xBC && hi != 0xBD {
            return "(nop)".to_string(); // Thumb-2-only/undef (BKPT etc.)
        }
        let p = (hw >> 8) & 1 != 0;
        let rlist = hw & 0xFF;
        if rlist == 0 && !p {
            return "(nop)".to_string(); // pop {}: emulator no-op
        }
        let mut s = fmt_list(rlist);
        if p {
            if s.is_empty() {
                s = "pc".to_string();
            } else {
                s.push_str(", pc");
            }
        }
        return format!("pop {{{}}}", s);
    }
    // --- STMIA/LDMIA (op11 0x18/0x19) -----------------------------------
    if op11 == 0x18 || op11 == 0x19 {
        let load = op11 == 0x19;
        let rn = (hw >> 8) & 7;
        let name = if load { "ldm" } else { "stm" };
        return format!("{} {}!, {{{}}}", name, reg(rn), fmt_list(hw & 0xFF));
    }
    // --- B<cond> / UDF / SWI (hw>>12 == 0xD) ---------------------------
    if (hw >> 12) == 0xD {
        let cond = (hw >> 8) & 0xF;
        let imm8 = hw & 0xFF;
        if cond == 0xF {
            return format!("svc #{}", fmt_imm(imm8));
        }
        if cond == 0xE {
            return format!("udf #{}", fmt_imm(imm8));
        }
        let imm8s = (imm8 as i8) as i32;
        let target = pc_base.wrapping_add((imm8s * 2) as u32) as i32;
        return format!("b{} #{}", cs(cond), fmt_off(target));
    }
    // --- B (unconditional, op11 0x1C) -----------------------------------
    if op11 == 0x1C {
        let imm11 = hw & 0x7FF;
        let imm11s = if imm11 & 0x400 != 0 {
            (imm11 as i32) - 0x800
        } else {
            imm11 as i32
        };
        let target = pc_base.wrapping_add((imm11s * 2) as u32) as i32;
        return format!("b #{}", fmt_off(target));
    }
    // --- BL/BLX immediate (op11 0x1E, 32-bit Thumb-1) --------------------
    if op11 == 0x1E {
        let imm10 = hw & 0x3FF;
        let j1 = (hw2 >> 10) & 1;
        let j2 = (hw2 >> 9) & 1;
        let raw = (imm10 << 12) | (j1 << 11) | (j2 << 10) | ((hw2 & 0x1FF) << 1);
        let off = if raw & 0x20_0000 != 0 {
            (raw | 0xFFC0_0000) as i32
        } else {
            raw as i32
        };
        let target = addr.wrapping_add(4).wrapping_add(off as u32) as i32;
        if (hw2 & 0xF800) == 0xF800 {
            return format!("bl #{}", fmt_off(target));
        }
        if (hw2 & 0xF800) == 0xE800 {
            return format!("blx #{}", fmt_off(target));
        }
        return format!("(t32 {:04x} {:04x})", hw, hw2);
    }
    // --- fallback: unknown -> (unk) --------------------------------------
    format!("(unk {:04x})", hw)
}
