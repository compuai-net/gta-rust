//! Regression test: THUMB LDR/STR immediate-offset scaling is
//! transfer-width dependent (ARMv4T THUMB, single data-transfer immediate):
//!
//!   word  LDR/STR  [Rn,#imm5*4]   offset = imm5 * 4
//!   byte  LDRB/STRB [Rn,#imm5]    offset = imm5 * 1
//!   half  LDRH/STRH [Rn,#imm5*2]  offset = imm5 * 2
//!
//! Why this exists: the emibios boot screen (real THUMB BIOS code) re-arms its
//! wobble/copper DMA with `strh rX, [rDMA0, #imm]` (off 0xa / 0x2e from
//! 0x040000B0 -> DMA0CNT_H 0xBA / DMA3CNT_H 0xDE). A uniform `imm5*4` scale
//! doubled/halved those offsets, so the CNT_H re-arm landed on DMA1CNT_L
//! (0xC4) instead and the DMAs never armed -> the logo rendered as fragments
//! on gray. (See docs/NEXT-STEPS-boot-screen.md.)
//!
//! IMPORTANT (anti-circularity lesson): the expected addresses/values below are
//! hand-derived from the ARM architecture encoding, NOT captured from this
//! emulator or the C++ reference (which shared the same imm5*4 defect, so a
//! C++-golden here would only re-encode the bug). Each case pins BOTH the
//! correct address and that the old `imm5*4` address was left untouched.

use gba_core::bus::MemBus;
use gba_core::cpu::Cpu;
use gba_tests::{TestBus, EWRAM_BASE};

/// Scratch base register value (inside EWRAM, away from the fetch slot).
const BASE: u32 = 0x0201_0000;

/// Encode a THUMB single-data-transfer immediate halfword.
/// Field layout (matches the decoder): op11=[15:11], imm5=[10:6], Rn=[5:3], Rt=[2:0].
fn enc(op11: u32, imm5: u32, rn: u32, rt: u32) -> u16 {
    ((op11 << 11) | (imm5 << 6) | (rn << 3) | rt) as u16
}

/// Place `hw` at EWRAM_BASE, run one THUMB instruction with r[rn]=BASE and
/// r[rt]=rt_val, returning the post-state bus + cpu. `prefill` seeds scratch
/// memory before the instruction executes (for load-source checks).
fn exec_thumb<F>(hw: u16, rn: usize, rt: usize, rt_val: u32, prefill: F) -> (TestBus, Cpu)
where
    F: FnOnce(&mut TestBus),
{
    let mut bus = TestBus::new();
    bus.ewram[0] = (hw & 0xFF) as u8; // instruction halfword @ EWRAM_BASE
    bus.ewram[1] = (hw >> 8) as u8;
    prefill(&mut bus);
    let mut cpu = Cpu::new();
    cpu.reset(0x0800_0000);
    cpu.thumb = true;
    cpu.r[15] = EWRAM_BASE + 8; // core convention: r15 == fetch_addr + 8
    cpu.r[rn] = BASE;
    cpu.r[rt] = rt_val;
    cpu.step_thumb(&mut bus);
    (bus, cpu)
}

const IMB5: u32 = 5; // imm5 field value used by every case below

#[test]
fn strh_offsets_by_two_not_four() {
    // STRH r1, [r0, #imm5*2]  (op11=16). Correct: BASE+5*2=0x...0A. Old bug: BASE+5*4=0x...14.
    let hw = enc(16, IMB5, 0, 1);
    let (mut bus, _cpu) = exec_thumb(hw, 0, 1, 0xBEEF, |_| {});
    assert_eq!(
        bus.read16(BASE + IMB5 * 2, 0, false),
        0xBEEF,
        "STRH must store at base + imm5*2"
    );
    assert_eq!(
        bus.read16(BASE + IMB5 * 4, 0, false),
        0x0000,
        "STRH must NOT touch base + imm5*4 (old defect address)"
    );
}

#[test]
fn strb_offsets_by_one_not_four() {
    // STRB r1, [r0, #imm5]  (op11=14). Correct: BASE+5. Old bug: BASE+20.
    let hw = enc(14, IMB5, 0, 1);
    let (mut bus, _cpu) = exec_thumb(hw, 0, 1, 0xAB, |_| {});
    assert_eq!(
        bus.read8(BASE + IMB5, 0, false),
        0xAB,
        "STRB must store at base + imm5*1"
    );
    assert_eq!(
        bus.read8(BASE + IMB5 * 4, 0, false),
        0x00,
        "STRB must NOT touch base + imm5*4 (old defect address)"
    );
}

#[test]
fn ldrh_loads_from_two_not_four() {
    // LDRH r1, [r0, #imm5*2]  (op11=17). Seed correct (0x1234) and defect (0x5678) slots.
    let hw = enc(17, IMB5, 0, 1);
    let (_bus, cpu) = exec_thumb(hw, 0, 1, 0, |b| {
        b.write16(BASE + IMB5 * 2, 0x1234, 0);
        b.write16(BASE + IMB5 * 4, 0x5678, 0);
    });
    assert_eq!(
        cpu.r[1], 0x1234,
        "LDRH must load from base + imm5*2 (not the imm5*4 defect slot)"
    );
}

#[test]
fn ldrb_loads_from_one_not_four() {
    // LDRB r1, [r0, #imm5]  (op11=15). Seed correct (0xCD) and defect (0xEF) slots.
    let hw = enc(15, IMB5, 0, 1);
    let (_bus, cpu) = exec_thumb(hw, 0, 1, 0, |b| {
        b.write8(BASE + IMB5, 0xCD, 0);
        b.write8(BASE + IMB5 * 4, 0xEF, 0);
    });
    assert_eq!(
        cpu.r[1], 0xCD,
        "LDRB must load from base + imm5*1 (not the imm5*4 defect slot)"
    );
}

#[test]
fn str_word_still_offsets_by_four() {
    // STR r1, [r0, #imm5*4]  (op11=12). Word scale is *4 in both old and new code.
    let hw = enc(12, IMB5, 0, 1);
    let (mut bus, _cpu) = exec_thumb(hw, 0, 1, 0xDEAD_BEEF, |_| {});
    assert_eq!(
        bus.read32(BASE + IMB5 * 4, 0, false),
        0xDEAD_BEEF,
        "STR (word) must store at base + imm5*4"
    );
}

#[test]
fn ldr_word_still_loads_from_four() {
    // LDR r1, [r0, #imm5*4]  (op11=13).
    let hw = enc(13, IMB5, 0, 1);
    let (_bus, cpu) = exec_thumb(hw, 0, 1, 0, |b| {
        b.write32(BASE + IMB5 * 4, 0xCAFE_BABE, 0);
    });
    assert_eq!(
        cpu.r[1], 0xCAFE_BABE,
        "LDR (word) must load from base + imm5*4"
    );
}
