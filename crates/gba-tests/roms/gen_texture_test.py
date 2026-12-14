#!/usr/bin/env python3
"""Generate data/texture_test.gba -- DMA texture-upload count test.

Reproduces the Crash Bandicoot XS (ACQP) bug class: a DMA-driven texture /
palette upload whose transfer count is off by one writes ONE EXTRA UNIT past
the intended region, corrupting whatever follows (guard region / palette).

The emulator had `transfers = CNT_L + 1` (hardware off-by-one; C++ reference
and early gta-rust). Real hardware + mGBA `dma.c GBADMAReload`: CNT_L IS the
number of transfers (0 = max). Fixed 2026-12-14 (gta-rust dma.rs).

ROM design (Mode 3 framebuffer + self-check, no IRQs, no BIOS):

  Phase 1 (texture, 32-bit DMA3 -- Crash-faithful):
    src 0x08001000 (cart: 64 rainbow words + 4 guard words 0x7FFF7FFF)
    dst 0x06010000 (VRAM, inside Mode-3 FB), CNT_L3 = 64  -> 256 bytes
    sentinels: 0x5A5A5A5A x4 pre-filled at 0x06010100 (just past dst)
    checks:  word @0x06010100 still 0x5A5A5A5A (no extra-unit leak)
             word @0x060100FC == P1[63]          (payload complete)
    On a buggy (+1) emulator the 65th unit copies guard word 0x7FFF7FFF
    over the sentinel -> FAIL, and the re-upload paints a white band.

  Phase 2 (palette-style, 16-bit DMA3 -- cart-proven path):
    src 0x08001180 (cart: 16 red-gradient halfwords + 8 guard 0xBEEF)
    dst 0x05000200 (palette RAM, entries 256..271), CNT_L3 = 16 -> 32 bytes
    sentinel 0x3C3C3C3C x2 pre-filled at 0x05000220 (just past dst)
    checks:  word @0x05000220 intact; halfword @0x0500021E == P2h[15]

  Result: flag halfword -> EWRAM 0x02000200 (0 = PASS, 1 = FAIL);
          screen painted green (0x03E0) on PASS / red (0x7C00) on FAIL;
          phase-1 texture re-uploaded so the pattern is visible on screen.

Layout (0x4000):
  0x000  b main
  0x0A0  cartridge header (title GBATEXT, code AGBT, fixed 0x96, cks)
  0x0C0  code
  0x1000 P1: 64 words + 4 guard words      (ends 0x1110)
  0x1180 P2: 16 halfwords + 8 guard halfs  (ends 0x11B0)
  0x1200 pool: sentinels + expected payloads (ends 0x1210)
"""
import sys, re
sys.path.insert(0, '/workspace/.local/lib/python3.12/site-packages')
import keystone

ROM_SIZE = 0x4000
MAIN_OFF = 0xC0
P1_OFF   = 0x1000
P2_OFF   = 0x1180
POOL_OFF = 0x1200

GREEN, RED = 0x03E0, 0x7C00          # GBATEK BGR555 (R=bits10-14, B=bits0-4)
VRAM_SENT  = 0x5A5A5A5A
PAL_SENT   = 0x3C3C3C3C
GUARD1     = 0x7FFF7FFF              # white pixels (visible leak)
GUARD2     = 0xBEEF

def px(k):
    """Rainbow pixel k as BGR555 halfword."""
    r = k & 0x1F
    g = (3 * k) & 0x1F
    b = (7 * k) & 0x1F
    return b | (g << 5) | (r << 10)

P1 = [px(2 * i) | (px(2 * i + 1) << 16) for i in range(64)]   # 64 words
P2 = [(0x7C00 | (i & 0x1F)) & 0xFFFF for i in range(16)]      # 16 halfwords

def rol32(v, r):
    return ((v << r) | (v >> (32 - r))) & 0xFFFFFFFF if r else v & 0xFFFFFFFF

def imm_encodable(imm):
    return any(rol32(imm, r) <= 0xFF for r in range(0, 32, 2))

DP = {"mov","mvn","add","adc","sub","sbc","cmp","cmn","orr","orn","and","andt",
      "eor","bic","tst","teq"}

def validate(asm):
    bad = []
    for line in asm.splitlines():
        line = line.split('@')[0].strip()
        if not line:
            continue
        m = re.match(r'([a-z]+)\s+(.*)', line)
        if not m:
            continue
        mn, rest = m.group(1), m.group(2)
        imms = [int(x, 0) for x in re.findall(r'#(0x[0-9A-Fa-f]+|\d+)', rest)]
        if mn in DP:
            for v in imms:
                if not imm_encodable(v):
                    bad.append((line, v))
        elif mn in ('str','strh','strb','ldrb','ldrh','ldr'):
            for v in imms:
                if v > 0xFFF:
                    bad.append((line, v))
    return bad

CODE = f"""
main:
    @ ---- DISPCNT = 3 (Mode 3) ----
    mov r0, #0x04000000
    mov r1, #3
    strh r1, [r0]

    @ ---- pool pointer r10 = 0x08001200 ----
    mov r10, #0x08000000
    add r10, r10, #0x1000
    add r10, r10, #0x200

    @ ---- sentinels: VRAM guard region 0x06010100 (4 words) ----
    ldr r1, [r10]                     @ 0x5A5A5A5A
    mov r0, #0x06000000
    add r0, r0, #0x10000
    add r0, r0, #0x100
    str r1, [r0]
    str r1, [r0, #4]
    str r1, [r0, #8]
    str r1, [r0, #12]

    @ ---- sentinels: palette guard 0x05000220 (2 words) ----
    ldr r1, [r10, #4]                 @ 0x3C3C3C3C
    mov r2, #0x05000000
    add r2, r2, #0x220
    str r1, [r2]
    str r1, [r2, #4]

    mov r4, #0                        @ result bits: 0=p1 bad, 1=p2 bad (inverted: set=badd)

    @ ================= PHASE 1: texture upload, DMA3 32-bit =================
    @ SAD3=0x08001000 DAD3=0x06010000 CNT_L3=64 CNT_H3=0x8400
    mov r0, #0x08000000
    add r0, r0, #0x1000
    mov r1, #0x06000000
    add r1, r1, #0x10000
    mov r3, #0x04000000
    add r3, r3, #0xD4                 @ DMA3 block: SAD +0, DAD +4, CNT_L +8, CNT_H +0xA
    str r0, [r3]
    str r1, [r3, #4]
    mov r0, #64
    strh r0, [r3, #8]                 @ CNT_L3 = 64 (hardware: CNT_L IS the count)
    mov r0, #0x8400                   @ enable + immediate + 32-bit
    strh r0, [r3, #0xA]
    bl delay

    @ check guard word @0x06010100 == sentinel
    ldr r1, [r10]
    mov r0, #0x06000000
    add r0, r0, #0x10000
    add r0, r0, #0x100
    ldr r2, [r0]
    cmp r1, r2
    bne .Lp1bad
    @ check payload word @0x060100FC == P1[63]
    mov r0, #0x06000000
    add r0, r0, #0x10000
    ldr r1, [r10, #8]
    ldr r2, [r0, #0xFC]
    cmp r1, r2
    bne .Lp1bad
    b .Lp1ok
.Lp1bad:
    orr r4, r4, #1
.Lp1ok:

    @ ================= PHASE 2: palette upload, DMA3 16-bit =================
    @ SAD3=0x08001180 DAD3=0x05000200 CNT_L3=16 CNT_H3=0x8000
    mov r0, #0x08000000
    add r0, r0, #0x1000
    add r0, r0, #0x180
    mov r1, #0x05000000
    add r1, r1, #0x200
    mov r3, #0x04000000
    add r3, r3, #0xD4
    str r0, [r3]
    str r1, [r3, #4]
    mov r0, #16
    strh r0, [r3, #8]                 @ CNT_L3 = 16 (halfword units -> 32 bytes)
    mov r0, #0x8000                   @ enable + immediate (16-bit)
    strh r0, [r3, #0xA]
    bl delay

    @ check guard word @0x05000220 == sentinel
    ldr r1, [r10, #4]
    mov r2, #0x05000000
    add r2, r2, #0x220
    ldr r0, [r2]
    cmp r1, r0
    bne .Lp2bad
    @ check payload halfword @0x0500021E == P2h[15]
    mov r2, #0x05000000
    add r2, r2, #0x200
    ldrh r1, [r10, #0xC]
    ldrh r0, [r2, #0x1E]
    cmp r1, r0
    bne .Lp2bad
    b .Lp2ok
.Lp2bad:
    orr r4, r4, #2
.Lp2ok:

    @ ---- result flag -> EWRAM 0x02000200 (0=PASS, 1=FAIL) ----
    mov r0, #0x02000000
    add r0, r0, #0x200
    mov r1, r4                     @ raw bits: 1=phase1 bad, 2=phase2 bad
    strh r1, [r0]

    @ ---- screen fill: green PASS / red FAIL ----
    mov r6, #0x03E0
    cmp r4, #0
    movne r6, #0x7C00
    mov r0, #0x06000000
    mov r1, #16384                    @ fill 0x06000000..0x06010000 ONLY:
                                      @ stop exactly at the texture so the
                                      @ guard @0x06010100 stays observable for
                                      @ the test's independent assertions
.Lfill:
    str r6, [r0], #4
    sub r1, r1, #1
    cmp r1, #0
    bne .Lfill

    @ ---- re-upload phase-1 texture (visible proof of the upload) ----
    mov r0, #0x08000000
    add r0, r0, #0x1000
    mov r1, #0x06000000
    add r1, r1, #0x10000
    mov r3, #0x04000000
    add r3, r3, #0xD4
    str r0, [r3]
    str r1, [r3, #4]
    mov r0, #64
    strh r0, [r3, #8]
    mov r0, #0x8400
    strh r0, [r3, #0xA]

.Lspin:
    b .Lspin

delay:
    mov r9, #4096
.Ld:
    sub r9, r9, #1
    cmp r9, #0
    bne .Ld
    bx lr
"""

def build():
    bad = validate(CODE)
    if bad:
        for line, v in bad:
            print(f"gen_texture: INVALID immediate {hex(v)} in: {line}", file=sys.stderr)
        sys.exit(1)
    ks = keystone.Ks(keystone.KS_ARCH_ARM, keystone.KS_MODE_ARM)
    enc, count = ks.asm(CODE, addr=0x08000000 + MAIN_OFF)
    if enc is None or count == 0:
        print("gen_texture: keystone assembly failed", file=sys.stderr)
        sys.exit(1)
    rom = bytearray(ROM_SIZE)
    assert MAIN_OFF + len(enc) <= P1_OFF, f"code overruns data ({len(enc)} B)"
    rom[MAIN_OFF:MAIN_OFF + len(enc)] = enc
    rom[0x00:0x04] = (0xEA000000 | ((MAIN_OFF // 4) - 2)).to_bytes(4, 'little')
    t = b"GBATEXT".ljust(12, b"\x00")
    rom[0xA0:0xAC] = t
    rom[0xAC:0xB0] = b"AGBT"
    rom[0xB2] = 0x96
    rom[0xBD] = ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF)
    # P1: 64 words + 4 guard words
    for i, w in enumerate(P1):
        rom[P1_OFF + 4*i:P1_OFF + 4*i + 4] = w.to_bytes(4, 'little')
    for i in range(4):
        o = P1_OFF + 256 + 4*i
        rom[o:o+4] = GUARD1.to_bytes(4, 'little')
    # P2: 16 halfwords + 8 guard halfwords
    for i, h in enumerate(P2):
        rom[P2_OFF + 2*i:P2_OFF + 2*i + 2] = h.to_bytes(2, 'little')
    for i in range(8):
        o = P2_OFF + 32 + 2*i
        rom[o:o+2] = GUARD2.to_bytes(2, 'little')
    # pool
    rom[POOL_OFF:POOL_OFF+4]     = VRAM_SENT.to_bytes(4, 'little')
    rom[POOL_OFF+4:POOL_OFF+8]   = PAL_SENT.to_bytes(4, 'little')
    rom[POOL_OFF+8:POOL_OFF+12]  = P1[63].to_bytes(4, 'little')
    rom[POOL_OFF+12:POOL_OFF+14] = P2[15].to_bytes(2, 'little')
    chk_ok = (rom[0xBD] == ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF))
    return bytes(rom), count, chk_ok

def main():
    out = "/workspace/gta-rust/crates/gba-tests/data/texture_test.gba"
    rom, count, chk = build()
    with open(out, "wb") as f:
        f.write(rom)
    print(f"gen_texture: wrote {out}: {count} instr, checksum_ok={chk}, size={len(rom)}")
    # constants for the Rust test (dma_texture.rs)
    tex_off = 0x10000
    row, byte_in_row = divmod(tex_off, 480)
    print(f"  P1[63]        = 0x{P1[63]:08X}")
    print(f"  P2h[15]       = 0x{P2[15]:04X}")
    print(f"  texture @ FB row {row} x {byte_in_row//2}; fb index base = {row*240 + byte_in_row//2}")
    print(f"  px(10)        = 0x{px(10):04X}  (fb[{row*240 + byte_in_row//2 + 10}])")
    print(f"  px(0)         = 0x{px(0):04X}")

if __name__ == "__main__":
    main()
