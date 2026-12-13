#!/usr/bin/env python3
"""gen_swi_suite.py -- generate the project's own SWI #6 (Div) suite ROMs.

Emits into crates/gba-tests/data/:
  swi_div.gba        ARM runner, direct `svc #6` (0xEF060000)
  swi_div_thumb.gba  same runner, but the SWI goes through a genuine THUMB
                     island (`svc #6` = 0xDF06 + `bx lr` = 0x4770, entered
                     with lr preloaded so the island returns cleanly) --
                     this exercises the THUMB svc decode path of the native
                     SWI bridge in gba-core cpu.rs.

Contract under test (gba-core cpu.rs svc_div, "Retail semantics"):
  r0 = a / b (signed, truncates toward zero)
  r1 = a % b (sign of dividend)
  r3 = |quotient|
  b == 0: registers left unchanged (documented simplification; retail hangs)
  i32::MIN / -1 wraps to 0x80000000 like the hardware.

Verdict protocol (read by crates/gba-tests/tests/swi_suite.rs):
  0x0200AB00 = fail count (0 = all passed)
  0x0200AB04 = index of first failing case (0xFFFFFFFF = none)
  screen: mode 4 solid green (pass) / red (fail), headless PNG readable.
"""
import os
from keystone import Ks, KS_ARCH_ARM, KS_MODE_ARM, KS_MODE_THUMB

OUT_DIR = os.path.join(os.path.dirname(__file__), "..", "crates", "gba-tests", "data")
MIN32, MAX32 = 0x80000000, 0x7FFFFFFF
NEG = lambda v: v & 0xFFFFFFFF

# (a, b, expected_q, expected_r, expected_absq); eabs == 0xFFFFFFFF marks the
# documented div-by-zero case (registers must stay unchanged).
CASES = [
    (7, 2, 3, 1, 3),
    (NEG(-7), 2, NEG(-3), NEG(-1), 3),
    (7, NEG(-2), NEG(-3), 1, 3),
    (NEG(-7), NEG(-2), 3, NEG(-1), 3),
    (1, 1, 1, 0, 1),
    (0, 5, 0, 0, 0),
    (MAX32, 1, MAX32, 0, MAX32),
    (MIN32, 1, MIN32, 0, MIN32),
    (MIN32, NEG(-1), MIN32, 0, MIN32),
    (NEG(-1), NEG(-1), 1, 0, 1),
    (100, NEG(-7), NEG(-14), 2, 14),
    (NEG(-100), 7, NEG(-14), NEG(-2), 14),
    (MIN32, 2, 0xC0000000, 0, 0x40000000),
    (MIN32, NEG(-2), 0x40000000, 0, 0x40000000),
    (123456, NEG(-1000), NEG(-123), 456, 123),
    (NEG(-123456), 1000, NEG(-123), NEG(-456), 123),
    (1, NEG(-1), NEG(-1), 0, 1),
    (MAX32, NEG(-1), 0x8000_0001, 0, MAX32),  # MAX32 / -1 = -0x7FFFFFFF (NOT NEG(MAX32)!)
    (MIN32, MAX32, NEG(-1), NEG(-1), 1),
    (25, 0, 25, 0, 0xFFFFFFFF),
    (NEG(-9), 0, NEG(-9), 0, 0xFFFFFFFF),
]

VERDICT_ADDR = 0x0200AB00
FIRST_FAIL_ADDR = 0x0200AB04

# The SWI site. @SVC@ is replaced per variant; the THUMB variant preloads lr
# with (add lr, pc, #0) == the instruction two slots ahead, so the island's
# `bx lr` resumes the ARM loop right after `bx r12`.
# Project SWI convention (C++ reference cpu.cpp:673 + emibios div.s): the
# ARM SWI number lives in imm24>>16, i.e. `swi #(n<<16)` -> svc #0x60000.
# A bare `svc #6` (imm24=6, the ARM-standard encoding) would NOT dispatch.
SVC_ARM = "    svc #0x60000"
SVC_THUMB = """    ldr r12, =@ISLAND@
    add lr, pc, #0
    bx r12"""

RUNNER = """
entry:
    ldr sp, =0x03007F00
    mov r7, #0
    ldr r9, =0xFFFFFFFF
    ldr r4, =@TABLE@
    ldr r6, =@TABLE_END@
    mov r10, #0
    ldr r8, =0xDEADBEEF
    ldr r5, =0x0200AB00
    str r8, [r5]
loop:
    ldr r0, [r4]
    ldr r1, [r4, #4]
    ldr r2, =0xDEAD0000
    ldr r3, =0xCAFE0000
@SVC@
    ldr r5, [r4, #8]
    cmp r0, r5
    bne fail
    ldr r5, [r4, #12]
    cmp r1, r5
    bne fail
    ldr r5, [r4, #16]
    ldr r8, =0xFFFFFFFF
    cmp r5, r8
    beq div0
    cmp r3, r5
    bne fail
    b next
div0:
    ldr r5, [r4]
    cmp r0, r5
    bne fail
    ldr r5, =0xCAFE0000
    cmp r3, r5
    bne fail
next:
    add r4, r4, #20
    add r10, r10, #1
    cmp r4, r6
    blt loop
    b done
fail:
    ldr r8, =0xFFFFFFFF
    cmp r9, r8
    bne noset
    mov r9, r10
noset:
    add r7, r7, #1
    add r4, r4, #20
    add r10, r10, #1
    cmp r4, r6
    blt loop
done:
    ldr r5, =0x0200AB00
    str r7, [r5]
    ldr r5, =0x0200AB04
    str r9, [r5]
    ldr r0, =0x05000000
    ldr r1, =0x03E0
    strh r1, [r0]
    ldr r1, =0x7C00
    strh r1, [r0, #2]
    ldr r0, =0x04000000
    mov r1, #4
    strh r1, [r0]
    ldr r0, =0x06000000
    ldr r1, =76800
    mov r2, #0
    cmp r7, #0
    movne r2, #1
fill:
    strb r2, [r0], #1
    subs r1, r1, #1
    bne fill
spin:
    b spin
"""

ISLAND_THUMB_BYTES = bytes([0x06, 0xDF, 0x70, 0x47])  # svc #6 ; bx lr


def build(name, thumb):
    ks = Ks(KS_ARCH_ARM, KS_MODE_ARM)
    svc_src = SVC_THUMB if thumb else SVC_ARM
    # pass 1: measure code length (island placeholder address dummy)
    src1 = (RUNNER.replace("@SVC@", svc_src)
            .replace("@ISLAND@", "0x08000400")
            .replace("@TABLE_END@", "0x08000500")
            .replace("@TABLE@", "0x08000300"))
    enc, _ = ks.asm(src1, 0x08000000)
    code_len = len(enc)
    code_base = 0xC0
    island_off = code_base + code_len
    island_len = 4 if thumb else 0
    table_off = island_off + island_len
    table_off = (table_off + 3) // 4 * 4
    table_addr = 0x08000000 + table_off
    end_addr = table_addr + len(CASES) * 20
    src2 = (RUNNER.replace("@SVC@", svc_src)
            .replace("@ISLAND@", f"0x{0x08000000 + island_off | 1:08x}")
            .replace("@TABLE_END@", f"0x{end_addr:08x}")
            .replace("@TABLE@", f"0x{table_addr:08x}"))
    enc2, _ = ks.asm(src2, 0x08000000)
    assert len(enc2) == code_len, (len(enc2), code_len)
    img = bytearray(0xC0)
    img[0:4] = (0xEA000000 | (code_base // 4 - 2)).to_bytes(4, "little")
    img[0xA0:0xAC] = b"SWIDIVRUST\x00\x00"   # 12-byte title field
    img[0xAC:0xB0] = b"SWID"
    img[0xB0:0xB2] = b"01"
    assert len(img) == 0xC0, len(img)
    img += bytes(enc2)
    img += ISLAND_THUMB_BYTES if thumb else b""
    while len(img) % 4:
        img += b"\x00"
    assert len(img) == table_off, (len(img), table_off)
    for (a, b, eq, er, ea) in CASES:
        for v in (a, b, eq, er, ea):
            img += v.to_bytes(4, "little")
    path = os.path.join(OUT_DIR, name)
    with open(path, "wb") as f:
        f.write(img)
    print(f"wrote {path}: {len(img)} bytes, {len(CASES)} cases, code {code_len} bytes, "
          f"island @ {island_off + 0x08000000:08x}{' (thumb)' if thumb else ''}")


def main():
    os.makedirs(OUT_DIR, exist_ok=True)
    build("swi_div.gba", thumb=False)
    build("swi_div_thumb.gba", thumb=True)


if __name__ == "__main__":
    main()
