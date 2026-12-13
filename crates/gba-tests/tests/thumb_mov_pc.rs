//! Regression test: THUMB `MOV PC, Rm` (0x46xx family, Rd=15) must BRANCH.
//!
//! Why this exists (ROM ground truth, Castlevania: Harmony of Dissonance EU):
//!   0x080BDE68: push {lr}          ; F
//!   0x080BDE6A: bl #0x080BDDA0     ; LR = (0x080BDE6A+4)|1 = 0x080BDE6F
//!   0x080BDE6E: movs r0, #0
//!   0x080BDE70: pop {pc}
//!   0x080BDDA0: mov pc, lr         ; stub epilogue 0xF746
//!   0x080BDDA4: <G body> ... 0x080BDE66: mov pc, lr   ; G epilogue
//! The decoder used to drop the r[15] write (step end overwrites r15 with
//! next+8), so both epilogues fell through: stub -> G body -> G epilogue ->
//! back into F's push {lr} -> endless F/G loop (cast.trace: 518k lines in
//! 10 frames, the same stores repeating).
//!
//! Gold sources (anti-circularity): the ROM bytes above (capstone-verified),
//! GBATEK ("a sub-routine may 'return' by MOV PC,R14" -- the standard THUMB
//! epilogue after `bl`, LR bit0=1), and real-hardware evidence that 0x46F7
//! = MOV PC,LR branches (STM32F103C8/Cortex-M3 serial trace, naken_asm#76).
//! Expected values are hand-derived from those sources, NOT from this
//! emulator's decoder.
//!
//! T-bit rule (ARMv4T): Thumb `MOV PC, Rm` branches to Rm & ~1 but does NOT
//! take the T bit from bit0 -- only BX/BLX/LDR{PC}/POP{PC} switch state.
//! Evidence: (a) mGBA isa-thumb.c MOV3 -> ThumbWritePC masks r0 & ~1 with no
//! mode change (the only emulator booting Castlevania HoD EU); (b) that ROM's
//! scene dispatch 0x08000530 `mov pc, r0` targets an ALWAYS-EVEN table
//! address (index*4 + base) -- a T-switch on even targets would decode the
//! THUMB bl-stubs (0xF001..) as ARM and black-screen the game on real
//! hardware too. An earlier revision of this file asserted the ARMv7/GBATEK
//! Bit0 convention (even -> ARM); that was decoder-mirrored, not spec-gold,
//! and is superseded by (a)+(b).

use gba_core::cpu::Cpu;
use gba_tests::{TestBus, EWRAM_BASE};

/// THUMB `mov pc, lr` = 0x46F7: 0100 0110, bit7=Rd[3]=1, bit6=Rm[3]=1,
/// Rm=110 (lr), Rd=111 -> 15. Verified against capstone 5.0.7.
const MOV_PC_LR: u16 = 0x46F7;

/// Place `code` (halfwords, index*2 = EWRAM offset) and run `steps` THUMB
/// instructions from EWRAM_BASE with r15 = base+8, r14 = lr, r4 = r4.
fn run_steps(code: &[u16], steps: usize, lr: u32, r4: u32) -> Cpu {
    let mut bus = TestBus::new();
    for (i, hw) in code.iter().enumerate() {
        bus.ewram[i * 2] = (*hw & 0xFF) as u8;
        bus.ewram[i * 2 + 1] = (*hw >> 8) as u8;
    }
    let mut cpu = Cpu::new();
    cpu.reset(0x0800_0000);
    cpu.thumb = true;
    cpu.r[15] = EWRAM_BASE + 8; // core convention: r15 == fetch_addr + 8
    cpu.r[14] = lr;
    cpu.r[4] = r4;
    for _ in 0..steps {
        cpu.step_thumb(&mut bus);
    }
    cpu
}

#[test]
fn mov_pc_lr_odd_target_returns_to_thumb() {
    // Castlevania pattern: LR carries bit0=1 (set by THUMB `bl`).
    // Target 0x02000125 -> branch to 0x02000124, stay Thumb.
    let cpu = run_steps(&[MOV_PC_LR], 1, 0x0200_0125, 0);
    assert_eq!(
        cpu.r[15],
        0x0200_0124 + 8,
        "mov pc, lr must branch to LR & ~1 (old bug: fell through to base+2)"
    );
    assert!(cpu.thumb, "odd LR target must stay in Thumb state");
}

#[test]
fn mov_pc_r4_odd_target_branches() {
    // 0x46A7 = mov pc, r4 (Rm=4 via bits[5:3]=100, bit6=0; Rd=15 via bit7).
    // ARMv4T: target = Rm & ~1; the T bit is NOT taken from Rm[0] (stays
    // Thumb -- already true here, so the branch is indistinguishable from
    // the old Bit0 rule for odd targets; the even-target case below is the
    // one that discriminates).
    let cpu = run_steps(&[0x46A7], 1, 0, 0x0200_0125);
    assert_eq!(cpu.r[15], 0x0200_0124 + 8);
    assert!(cpu.thumb);
}

#[test]
fn mov_pc_even_target_stays_in_thumb() {
    // ARMv4T Thumb MOV-PC does NOT switch state on an even target (see the
    // T-bit rule in the module header). This is the discriminating case:
    // pre-fix (T = bit0, ARMv7/GBATEK convention) an even target flipped to
    // ARM and black-screened Castlevania HoD (EU)'s always-even scene
    // dispatch; mGBA (ThumbWritePC) and real hardware stay in Thumb.
    let cpu = run_steps(&[MOV_PC_LR], 1, 0x0200_0124, 0);
    assert_eq!(cpu.r[15], 0x0200_0124 + 8, "even target masks to itself");
    assert!(cpu.thumb, "even target must STAY in Thumb (ARMv4T MOV-PC)");
}

#[test]
fn mov_r8_r8_nop_falls_through_unchanged() {
    // emibios TPAD nop filler 0x46C0 (mov r8, r8) must keep fall-through
    // behaviour and must NOT touch r8 or PC (guard for the fix above).
    let cpu = run_steps(&[0x46C0], 1, 0, 0);
    assert_eq!(cpu.r[15], EWRAM_BASE + 2 + 8, "mov r8, r8 falls through");
}

#[test]
fn castlevania_bl_stub_epilogue_sequence() {
    // End-to-end replica of the Castlevania F/stub pattern:
    //   +0x00: bl pair (hw1=0xF000, hw2=0xF803: imm11=3 -> off=+6)
    //          target = (base+0)+4+6 = base+0xA (stub), LR = (base+4)|1
    //   +0x04: movs r0, #0            <- return point (sentinel before)
    //   +0x06: mov r8, r8             (nop filler)
    //   +0x08: movs r0, r0            (pad)
    //   +0x0A: mov pc, lr             <- stub epilogue
    // Without the fix the stub falls through (+0x0C = zero bus) and the
    // return point never runs.
    let code = [0xF000u16, 0xF803, 0x2000, 0x46C0, 0x0000, MOV_PC_LR];
    let mut bus = TestBus::new();
    for (i, hw) in code.iter().enumerate() {
        bus.ewram[i * 2] = (*hw & 0xFF) as u8;
        bus.ewram[i * 2 + 1] = (*hw >> 8) as u8;
    }
    let mut cpu = Cpu::new();
    cpu.reset(0x0800_0000);
    cpu.thumb = true;
    cpu.r[15] = EWRAM_BASE + 8;
    cpu.r[0] = 0xDEAD_DEAD; // sentinel: must become 0 at the return point
    // Step 1: bl pair -> stub at base+0xA, LR = (base+4)|1.
    cpu.step_thumb(&mut bus);
    assert_eq!(cpu.r[14], (EWRAM_BASE + 4) | 1, "THUMB bl sets LR bit0=1");
    assert_eq!(cpu.r[15], (EWRAM_BASE + 0x0A) + 8, "bl reaches the stub");
    // Step 2: stub epilogue -> back to base+4 (return point), still Thumb.
    cpu.step_thumb(&mut bus);
    assert_eq!(
        cpu.r[15],
        (EWRAM_BASE + 4) + 8,
        "epilogue returns to the instruction after bl (old bug: fall-through)"
    );
    assert!(cpu.thumb, "epilogue return stays in Thumb");
    // Step 3: the return point executes -> sentinel replaced by 0.
    cpu.step_thumb(&mut bus);
    assert_eq!(cpu.r[0], 0, "return point ran (movs r0, #0)");
}
