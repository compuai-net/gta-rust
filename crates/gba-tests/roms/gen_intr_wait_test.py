#!/usr/bin/env python3
"""gen_intr_wait_test.py -- generate the project's own SWI #5 (VBlankIntrWait)
regression ROM (BIOS-less bridge path).

Emits into crates/gba-tests/data/:
  intr_wait.gba

Contract under test (gba-core swi.rs svc_intr_wait + cpu.rs intr wait gate):
  - With IE = 0 (no IRQ taken -- the Zelda hang signature) and a PPU-driven
    VBlank pending, SWI 0x05 must return with r0 = 1 (acked flags), r3 = 0,
    instead of parking the CPU forever.
  - A second SWI 0x05 after the next VBlank returns again.

Verdict protocol (read by crates/gba-tests/tests/intr_wait.rs):
  0x0200AB00 = fail count (0 = pass, 1 = case0 failed, 2 = timeout,
               3 = case1 failed)
  screen: mode 0 LCD on (white) = pass; LCD off = fail (timeout path).
"""
import os
from keystone import Ks, KS_ARCH_ARM, KS_MODE_ARM

OUT_DIR = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "data")
KARM = Ks(KS_ARCH_ARM, KS_MODE_ARM)

def asm_arm(src, addr=0x08000000):
    enc, n = KARM.asm(src, addr=addr)
    if not enc:
        raise RuntimeError(f"ARM asm failed @ {addr:#x}:\n{src}")
    return bytes(enc)

MAIN = r"""
    @ ---- setup ----
    ldr r4, =0x04000000
    mov r1, #0x80
    strh r1, [r4]            @ LCD on, mode 0 (forced blank white)
    ldr r4, =0x04000200
    mov r1, #0
    strh r1, [r4]            @ IE = 0 (no IRQ taken -- Zelda signature)
    ldr r4, =0x04000202
    mov r1, #0
    strh r1, [r4]            @ clear stale flags
    ldr r4, =0x04000004
    mov r1, #0x0008
    strh r1, [r4]            @ DISPSTAT: VBlank IRQ enable -> PPU sets IF0
    ldr r4, =0x04000208
    mov r1, #0
    strh r1, [r4]            @ IME = 0
    @ ---- wait for PPU vblank (bounded) ----
    ldr r5, =0x04000202
    mov r6, #0
.Lpoll1:
    ldrh r0, [r5]
    and r0, #1
    cmp r0, #0
    bne .Lcase0
    add r6, #1
    mov r7, #65536
    cmp r6, r7
    bhi .Ltimeout
    b .Lpoll1
.Lcase0:
    @ ---- case 0: SWI 0x05 must return with r0 = 1 ----
    mov r0, #1
    svc #0x50000
    cmp r0, #1
    bne .Lfail1
    cmp r3, #0
    bne .Lfail1
    @ ---- wait for the next vblank (bounded) ----
    ldr r5, =0x04000202
    mov r6, #0
.Lpoll2:
    ldrh r0, [r5]
    and r0, #1
    cmp r0, #0
    bne .Lcase1
    add r6, #1
    mov r7, #65536
    cmp r6, r7
    bhi .Ltimeout
    b .Lpoll2
.Lcase1:
    @ ---- case 1: second SWI 0x05 returns again ----
    mov r0, #1
    svc #0x50000
    cmp r0, #1
    bne .Lfail3
    @ ---- done: PASS ----
    b .Ldone
.Lfail1:
    ldr r4, =0x0200AB00
    mov r1, #1
    strb r1, [r4]
    b .Ldone
.Lfail3:
    ldr r4, =0x0200AB00
    mov r1, #3
    strb r1, [r4]
    b .Ldone
.Ltimeout:
    ldr r4, =0x0200AB00
    mov r1, #2
    strb r1, [r4]
    b .Ldone
.Ldone:
    @ infinite spin (headless runner kills after N frames)
.Lspin:
    b .Lspin
"""

def build():
    code = asm_arm(MAIN)
    rom = bytearray(1024)
    rom[0xA0:0xAA] = b" IntrWaitTst"   # game title
    rom[0xAC:0xB0] = b"IWIT"           # maker code
    rom[0xB2:0xB6] = b"0100"           # version
    rom[0x00:0x04] = (0x080000C0).to_bytes(4, "little")  # entry point
    rom[0xC0:0xC0 + len(code)] = code
    out = os.path.join(OUT_DIR, "intr_wait.gba")
    with open(out, "wb") as f:
        f.write(rom)
    print(f"wrote {out} ({len(rom)} bytes, code {len(code)} bytes)")

if __name__ == "__main__":
    build()



