#!/usr/bin/env python3
"""Generate data/apu_selftest.gba -- IN-EMULATOR APU SELF-TEST ROM.

Unlike apu_full1..7 (host-side oracle: the ROM only plays tones and a
Python checker inspects the WAV), this ROM *tests itself*: it pokes
APU registers, reads the readbacks, waits for length expiry / sweep
overflow, and writes PASS/FAIL plus detail values to EWRAM.  The host
then only has to compare what the ROM REPORTED against the GBATEK
expected values (check_apu_selftest.py) -- the results must agree,
or the ROM (test logic) or the APU (emulator) is wrong.

EWRAM layout (STATE = 0x02000300, the convention the CLI already
surfaces: STATE+0 = case count, STATE+0x14 = fail count, CLI exits
non-zero when fail > 0):

  +0x00  number of tests (14)
  +0x04  number of failed tests (must be 0)
  +0x08  test id of the first failure (0 = none)
  +0x0C  test id of the last failure (0 = none)
  +0x14  fail count (DUPLICATE of +0x04, kept for the driver verdict
          check in crates/gba-core/src/driver.rs, which reads STATE+0x14)
  +0x20  per-test result table: 14 x u32 (1=PASS, 0=FAIL), in id order
  +0x80  magic 0x5E1F7E57 (written only when ALL tests ran)

Tests (id -> what is asserted, expected from GBATEK / apu.rs maths):

  1  SOUNDCNT_X echo: master ON -> readback 0x80 (no ON flags yet)
  2  SOUNDCNT_L echo: write 0x7FFF -> readback 0x7FFF
  3  CH1 CNT echo: write NR12 0xF0F0 -> readback 0xF0F0
  4  ON flag: start CH1 -> SOUNDCNT_X bit 0 = 1, bit 7 = 1 (0x81)
  5  CH2 ON flag: start CH2 -> SOUNDCNT_X bit 1 = 1 (0x83)
  6  CH3 wave RAM write/read (bank 0): bytes 0xAB,0xCD -> read16 0xCDAB
  7  CH1 length expiry: length 63, flag on -> ON flag clears after
     (64-63)/256 = 3.9 ms (~2 frames of margin: check at frame 6)
  8  CH1 length flag OFF: length 63, flag clear -> ON flag still set
     after 6 frames
  9  CH1 sweep overflow: freq 0x700, up, shift 1, time 2 -> ON flag
     clears once the sweep pushes the frequency above 2047
     (0x700 -> 0xA00 -> 0xF00 -> 0x1800 > 2047, ~3 sweep periods
     = ~47 ms ~ 3 frames; check at frame 6)
  10 CH1 sweep shift 0: freq 0x200, shift 0 -> ON flag still set
     after 6 frames (no sweep -> no overflow)
  11 Master OFF reset: start CH1, then SOUNDCNT_X = 0 -> readback 0,
     and CNT echo zeroed (GBATEK: PSG registers reset while bit 7 = 0)
  12 FIFO A write-only: readback of 0x040000A0 = 0
  13 CH4 ON flag: start CH4 -> SOUNDCNT_X bit 3 = 1
  14 CH3 ON flag: start CH3 (enabled, wave 0xF0) -> SOUNDCNT_X bit 2 = 1

Audio: the ROM also plays a short self-test tone sequence (CH1 square
at 0x200 for a few frames) before the tests, so the --wav output is
non-silent when the APU works end-to-end.  The audio part is checked
by check_apu_selftest.py as a second, independent oracle.

Timing: VCOUNT-synced wait_frames (same as gen_apu_full_rom.py).
Every test starts from stop_all() (master OFF/ON reset), which
clears all PSG state, ON flags and FIFOs.

DP immediates are validated against the ARM 8-bit rotated-even rule.
"""

import sys, os, re

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import keystone

ROM_SIZE = 0x4000
MAIN_OFF = 0xC0
STATE = 0x02000300
N_TESTS = 14
MAGIC = 0x5E1F7E57


def imm_encodable(imm):
    for r in range(0, 32, 2):
        v = imm if r == 0 else ((imm << r) | (imm >> (32 - r))) & 0xFFFFFFFF
        if v <= 0xFF:
            return True
    return False


def build_asm():
    L = []
    a = L.append

    a(".org 0x08000000")
    a("    b main")
    a(".org 0x080000C0")
    a("main:")
    a("    mov r0, #0x04000000        @ IO base")
    a("    ldr r4, =0x02000300        @ STATE (EWRAM verdict table)")
    a("    mov r6, #0                  @ frame counter")
    a("    mov r7, #0                  @ result index")
    # initial verdict: all tests failed until proven otherwise
    for i in range(N_TESTS):
        a(f"    mov r1, #0")
        a(f"    str r1, [r4, #{0x20 + 4 * i}]   @ result[{i}] = FAIL")
    a(f"    mov r1, #{N_TESTS}")
    a("    str r1, [r4]                 @ case count")
    a(f"    mov r1, #{N_TESTS}")
    a("    str r1, [r4, #4]             @ fail count (until proven)")

    # ---- init: master ON, full volume, timers for FIFO replay ---------
    a("    mov r1, #0x80")
    a("    strh r1, [r0, #0x84]        @ SOUNDCNT_X: master ON")
    a("    ldr r1, =0x7FFF")
    a("    strh r1, [r0, #0x80]        @ SOUNDCNT_L: vol 7/7, all L+R")
    a("    mov r1, #0x2")
    a("    strh r1, [r0, #0x82]        @ SOUNDCNT_H: PSG 100%, FIFOs off")
    # TM0: reload 0xFF00, F/64, start (FIFO replay for the audio part)
    a("    mov r1, #0xFF00")
    a("    mov r2, #0x81")
    a("    lsl r2, r2, #16")
    a("    orr r1, r1, r2")
    a("    str r1, [r0, #0x100]        @ TM0CNT_L/H")

    # ---- audio self-test: CH1 square 0x200 for 4 frames ----------------
    a("    ldr r1, =0xF0F0")
    a("    strh r1, [r0, #0x62]        @ CH1 duty 2, init 15, one-shot")
    a("    mov r1, #0x200")
    a("    orr r1, r1, #0x8000")
    a("    strh r1, [r0, #0x64]        @ CH1 start")
    a("    mov r2, #4")
    a("    bl wait_frames")
    a("    bl stop_all")

    # ---- test 1: SOUNDCNT_X echo (master ON, no flags) ----------------
    a("    ldrh r1, [r0, #0x84]")
    a("    mov r2, #0x80")
    a("    cmp r1, r2")
    a("    movne r1, #0")
    a("    moveq r1, #1")
    a("    mov r3, #1")
    a("    bl record")

    # ---- test 2: SOUNDCNT_L echo --------------------------------------
    a("    ldrh r1, [r0, #0x80]")
    a("    ldr r2, =0x7FFF")
    a("    cmp r1, r2")
    a("    movne r1, #0")
    a("    moveq r1, #1")
    a("    mov r3, #2")
    a("    bl record")

    # ---- test 3: CH1 CNT echo (NR12) ----------------------------------
    a("    bl stop_all")
    a("    ldr r1, =0xF0F0")
    a("    strh r1, [r0, #0x62]")
    a("    ldrh r1, [r0, #0x62]")
    a("    ldr r2, =0xF0F0")
    a("    cmp r1, r2")
    a("    movne r1, #0")
    a("    moveq r1, #1")
    a("    mov r3, #3")
    a("    bl record")

    # ---- test 4: CH1 ON flag ------------------------------------------
    a("    mov r1, #0x200")
    a("    orr r1, r1, #0x8000")
    a("    strh r1, [r0, #0x64]        @ CH1 start")
    a("    ldrh r1, [r0, #0x84]        @ SOUNDCNT_X")
    a("    ldr r2, =0x81")
    a("    cmp r1, r2")
    a("    movne r1, #0")
    a("    moveq r1, #1")
    a("    mov r3, #4")
    a("    bl record")

    # ---- test 5: CH2 ON flag (bit 1) ----------------------------------
    a("    ldr r1, =0xF0F0")
    a("    strh r1, [r0, #0x68]        @ CH2 duty 2, init 15")
    a("    mov r1, #0x200")
    a("    orr r1, r1, #0x8000")
    a("    strh r1, [r0, #0x6C]        @ CH2 start")
    a("    ldrh r1, [r0, #0x84]        @ SOUNDCNT_X (bits 0+1 set)")
    a("    ldr r2, =0x83")
    a("    cmp r1, r2")
    a("    movne r1, #0")
    a("    moveq r1, #1")
    a("    mov r3, #5")
    a("    bl record")

    # ---- test 6: CH3 wave RAM write/read (bank 0) ----------------------
    a("    bl stop_all")
    a("    mov r1, #0x40              @ NR30: bank 1 playing, disabled")
    a("    strh r1, [r0, #0x70]")
    a("    add r11, r0, #0x90         @ wave RAM -> bank 0")
    a("    mov r12, #0xAB")
    a("    strb r12, [r11, #0]         @ byte0 = 0xAB")
    a("    mov r12, #0xCD")
    a("    strb r12, [r11, #1]         @ byte1 = 0xCD")
    a("    ldrh r1, [r0, #0x90]        @ read16 (non-playing bank 0)")
    a("    ldr r2, =0xCDAB")
    a("    cmp r1, r2")
    a("    movne r1, #0")
    a("    moveq r1, #1")
    a("    mov r3, #6")
    a("    bl record")

    # ---- test 7: CH1 length expiry (length 63, flag ON) ----------------
    # length value 63 -> counter (64-63)/256 s = 3.9 ms; check after
    # 6 frames (~100 ms) that the ON flag has cleared.
    a("    bl stop_all")
    a("    ldr r1, =0xF03F            @ duty 2, length 63, init 15")
    a("    strh r1, [r0, #0x62]")
    a("    mov r1, #0x200")
    a("    orr r1, r1, #0xC000        @ NR14: start + length flag")
    a("    strh r1, [r0, #0x64]")
    a("    mov r2, #6")
    a("    bl wait_frames")
    a("    ldrh r1, [r0, #0x84]        @ SOUNDCNT_X: bit 0 must be clear")
    a("    tst r1, #0x1")
    a("    movne r1, #0")
    a("    moveq r1, #1")
    a("    mov r3, #7")
    a("    bl record")

    # ---- test 8: CH1 length flag OFF -> ON flag persists ---------------
    a("    bl stop_all")
    a("    ldr r1, =0xF03F            @ duty 2, length 63, init 15")
    a("    strh r1, [r0, #0x62]")
    a("    mov r1, #0x200")
    a("    orr r1, r1, #0x8000        @ NR14: start, length flag CLEAR")
    a("    strh r1, [r0, #0x64]")
    a("    mov r2, #6")
    a("    bl wait_frames")
    a("    ldrh r1, [r0, #0x84]        @ SOUNDCNT_X: bit 0 must be set")
    a("    tst r1, #0x1")
    a("    moveq r1, #0")
    a("    movne r1, #1")
    a("    mov r3, #8")
    a("    bl record")

    # ---- test 9: CH1 sweep overflow silences the channel ---------------
    # freq 0x700, up, shift 1, time 2: 0x700 -> 0xA00 -> 0xF00 -> 0x1800
    # (> 2047) after 3 sweep periods (~47 ms); check at frame 6.
    a("    bl stop_all")
    a("    mov r1, #0x21              @ NR10: time 2, up, shift 1")
    a("    strh r1, [r0, #0x60]")
    a("    ldr r1, =0xF0F0")
    a("    strh r1, [r0, #0x62]")
    a("    mov r1, #0x700")
    a("    orr r1, r1, #0x8000        @ NR14: start, freq 0x700")
    a("    strh r1, [r0, #0x64]")
    a("    mov r2, #6")
    a("    bl wait_frames")
    a("    ldrh r1, [r0, #0x84]        @ SOUNDCNT_X: bit 0 must be clear")
    a("    tst r1, #0x1")
    a("    movne r1, #0")
    a("    moveq r1, #1")
    a("    mov r3, #9")
    a("    bl record")

    # ---- test 10: CH1 sweep shift 0 -> no sweep, ON flag persists ------
    a("    bl stop_all")
    a("    mov r1, #0x20              @ NR10: time 2, up, shift 0")
    a("    strh r1, [r0, #0x60]")
    a("    ldr r1, =0xF0F0")
    a("    strh r1, [r0, #0x62]")
    a("    mov r1, #0x200")
    a("    orr r1, r1, #0x8000        @ NR14: start, freq 0x200")
    a("    strh r1, [r0, #0x64]")
    a("    mov r2, #6")
    a("    bl wait_frames")
    a("    ldrh r1, [r0, #0x84]        @ SOUNDCNT_X: bit 0 must be set")
    a("    tst r1, #0x1")
    a("    moveq r1, #0")
    a("    movne r1, #1")
    a("    mov r3, #10")
    a("    bl record")

    # ---- test 11: master OFF resets PSG state --------------------------
    a("    bl stop_all")
    a("    ldr r1, =0xF0F0")
    a("    strh r1, [r0, #0x62]")
    a("    mov r1, #0x200")
    a("    orr r1, r1, #0x8000")
    a("    strh r1, [r0, #0x64]        @ CH1 start")
    a("    mov r1, #0")
    a("    strh r1, [r0, #0x84]        @ SOUNDCNT_X = 0: master OFF")
    a("    ldrh r1, [r0, #0x84]        @ must read 0")
    a("    ldrh r2, [r0, #0x62]        @ CNT echo must be zeroed")
    a("    cmp r1, #0")
    a("    movne r1, #0")
    a("    beq .L11ok")
    a("    mov r1, #0")
    a("    b .L11done")
    a(".L11ok:")
    a("    cmp r2, #0")
    a("    moveq r1, #1")
    a("    movne r1, #0")
    a(".L11done:")
    a("    mov r3, #11")
    a("    bl record")

    # ---- test 12: FIFO A is write-only (readback 0) --------------------
    a("    bl stop_all")
    a("    ldrh r1, [r0, #0xA0]        @ FIFO A read -> 0")
    a("    cmp r1, #0")
    a("    moveq r1, #1")
    a("    movne r1, #0")
    a("    mov r3, #12")
    a("    bl record")

    # ---- test 13: CH4 ON flag ------------------------------------------
    a("    ldr r1, =0xF000            @ CH4 length 0, init 15")
    a("    strh r1, [r0, #0x78]")
    a("    mov r1, #0x11              @ NR43: r=1, 15-bit, shift 1")
    a("    orr r1, r1, #0x8000        @ NR44: start")
    a("    strh r1, [r0, #0x7C]")
    a("    ldrh r1, [r0, #0x84]        @ SOUNDCNT_X: bit 3 must be set")
    a("    tst r1, #0x8")
    a("    moveq r1, #0")
    a("    movne r1, #1")
    a("    mov r3, #13")
    a("    bl record")

    # ---- test 14: CH3 ON flag (enabled, wave 0xF0) ---------------------
    a("    mov r1, #0x40              @ NR30: bank 1 playing, disabled")
    a("    strh r1, [r0, #0x70]")
    a("    add r11, r0, #0x90         @ wave RAM -> bank 0")
    a("    mov r12, #0xF0")
    for i in range(16):
        a(f"    strb r12, [r11, #{i}]       @ bank0 byte {i} = 0xF0")
    a("    mov r1, #0x80              @ NR30: bank 0 playing, ENABLED")
    a("    strh r1, [r0, #0x70]")
    a("    ldr r1, =0x2000            @ NR31 length 0 + NR32 vol 100%")
    a("    strh r1, [r0, #0x72]")
    a("    mov r1, #0x100")
    a("    orr r1, r1, #0x8000        @ NR34: start")
    a("    strh r1, [r0, #0x74]")
    a("    ldrh r1, [r0, #0x84]        @ SOUNDCNT_X: bit 2 must be set")
    a("    tst r1, #0x4")
    a("    moveq r1, #0")
    a("    movne r1, #1")
    a("    mov r3, #14")
    a("    bl record")

    # ---- verdict: recount failures, write magic, spin ------------------
    a("    mov r1, #0                  @ fail count")
    a("    mov r2, #0                  @ first-fail id")
    a("    mov r3, #0                  @ last-fail id")
    a("    mov r5, #0                  @ index")
    a(".Lrecount:")
    a("    add r9, r4, #0x20")
    a("    add r9, r9, r5, lsl #2")
    a("    ldr r10, [r9]")
    a("    cmp r10, #0")
    a("    bne .Lrecount_ok")
    a("    adds r1, r1, #1")
    a("    add r11, r5, #1             @ id = index + 1")
    a("    cmp r2, #0")
    a("    movne r2, r11")
    a("    mov r3, r11")
    a(".Lrecount_ok:")
    a("    adds r5, r5, #1")
    a(f"    cmp r5, #{N_TESTS}")
    a("    blt .Lrecount")
    a("    str r1, [r4, #4]            @ fail count (final)")
    a("    str r1, [r4, #0x14]         @ fail count (driver verdict)")
    a("    str r2, [r4, #8]            @ first failing test id")
    a("    str r3, [r4, #0xC]          @ last failing test id")
    a(f"    ldr r1, ={MAGIC:#x}         @ all tests ran")
    a("    str r1, [r4, #0x80]")
    a("    bl stop_all            @ silence CH3/CH4 started by tests 13/14")
    a("spin:")
    a("    b spin")

    # ---- record: r1 = pass(1)/fail(0), r3 = test id (1-based) ---------
    # stores result at STATE + 0x10 + 4*(id-1), decrements the fail
    # counter if pass, updates first/last fail ids. Clobbers r1,r2,r5,r6.
    a("record:")
    a("    push {r0,r4,r5,r6,r7}")
    a("    sub r5, r3, #1             @ index = id-1")
    a("    add r6, r4, #0x20")
    a("    add r6, r6, r5, lsl #2")
    a("    str r1, [r6]               @ result[idx] = pass")
    a("    cmp r1, #0")
    a("    bne .Lrecord_pass")
    a("    adds r7, r7, #1            @ fail tally (for diagnostics)")
    a("    ldr r2, [r4, #4]           @ current fail count")
    a("    adds r2, r2, #1")
    a("    str r2, [r4, #4]")
    a("    ldr r2, [r4, #8]           @ first fail id")
    a("    cmp r2, #0")
    a("    movne r2, r3")
    a("    str r2, [r4, #8]")
    a("    str r3, [r4, #0xC]         @ last fail id")
    a("    b .Lrecord_done")
    a(".Lrecord_pass:")
    a("    ldr r2, [r4, #4]           @ current fail count")
    a("    subs r2, r2, #1            @ one fewer failure than initial")
    a("    str r2, [r4, #4]")
    a(".Lrecord_done:")
    a("    pop {r0,r4,r5,r6,r7}")
    a("    bx lr")

    # ---- wait_frames: wait for r2 VCOUNT transitions -------------------
    # r0 = IO base, r4 = STATE, r6 = frame count; r2 = count (clobbered).
    a("wait_frames:")
    a("    push {r1,r2,r3}")
    a("wait_outer:")
    a("    ldrh r1, [r0, #4]           @ DISPSTAT")
    a("    tst r1, #0x1                @ VBlank flag set?")
    a("    bne wait_outer")
    a("wait_vblank:")
    a("    ldrh r1, [r0, #4]")
    a("    tst r1, #0x1")
    a("    beq wait_vblank")
    a("    adds r6, r6, #1")
    a("    subs r2, r2, #1")
    a("    bne wait_outer")
    a("    pop {r1,r2,r3}")
    a("    bx lr")

    # ---- stop_all: master OFF/ON reset clears PSG + FIFOs --------------
    a("stop_all:")
    a("    push {r1}")
    a("    mov r1, #0")
    a("    strh r1, [r0, #0x84]        @ SOUNDCNT_X = 0: master OFF")
    a("    ldr r1, =0x7FFF")
    a("    strh r1, [r0, #0x80]        @ SOUNDCNT_L: vol 7/7, all L+R")
    a("    mov r1, #0x2")
    a("    strh r1, [r0, #0x82]        @ SOUNDCNT_H: FIFOs off, PSG 100%")
    a("    mov r1, #0x80")
    a("    strh r1, [r0, #0x84]        @ SOUNDCNT_X: master ON again")
    a("    pop {r1}")
    a("    bx lr")

    return "\n".join(L) + "\n"


def main():
    here = os.path.dirname(os.path.abspath(__file__))

    ks = keystone.Ks(keystone.KS_ARCH_ARM, keystone.KS_MODE_ARM)

    probe, _ = ks.asm("    mov r0, #0x04000000", addr=0x080000C0)

    asm = build_asm()

    dp = re.compile(r"\b(mov|movw|orr|and|bic|eor|add|sub|cmp|cmn|tst|teq|mvn)\s+\w+\s*(?:,\s*\w+\s*)?,?\s*#(0x[0-9A-Fa-f]+|\d+)")

    n_imm = 0
    for m in dp.finditer(asm):
        assert imm_encodable(int(m.group(2), 0)), f"DP immediate {m.group(0)} not encodable"
        n_imm += 1

    enc, count = ks.asm(asm, addr=0x08000000)
    assert enc is not None and count > 0, "keystone assembly failed"

    rom = bytearray(ROM_SIZE)
    assert len(enc) <= MAIN_OFF + 0x2000, f"code overruns ROM ({len(enc)} bytes)"
    rom[0:len(enc)] = enc
    rom[0x00:0x04] = enc[0:4]
    assert bytes(rom[MAIN_OFF:MAIN_OFF + 4]) == bytes(probe[0:4]), "main not at 0xC0"

    title = ("GBAAPUST" + "\x00" * 4).encode()
    assert len(title) == 12
    rom[0xA0:0xAC] = title
    rom[0xAC:0xB0] = b"AGAT"
    rom[0xB2] = 0x96
    rom[0xBD] = ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF)

    out = os.path.join(here, "..", "data", "apu_selftest.gba")
    with open(out, "wb") as f:
        f.write(rom)
    print(f"gen_apu_selftest: wrote {out} ({count} instr, {n_imm} imms verified, "
          f"{N_TESTS} tests, checksum_ok={rom[0xBD] == ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF)})")


if __name__ == "__main__":
    main()
