#!/usr/bin/env python3
"""Generate tests/roms/fifo_stress.gba -- Step-10c FIFO-deadlock stress ROM.

Plan Step 10 acceptance: "No FIFO deadlock in repeated-DMA music loops."
The plan notes: "FIFO trigger/half-empty precision is a known hang cause
(risk register) -- test with a stress ROM."

The ROM emulates a classic DMA-fed music loop, 200 iterations:

  * TM0 free-runs at F/1 with reload 0xFF00 -> one overflow every 256
    cycles; FIFO B replays one signed-8-bit sample per overflow
    (SOUNDCNT_H: B-enable-RIGHT + B-vol-100%, timer select TM0).
  * Each iteration: 8 DIRECT byte pushes to FIFO_B, then a special-timing
    DMA1 refill (4 x 32-bit = 16 bytes, dest FIXED at the FIFO_B port,
    src fixed at an EWRAM buffer), then a BOUNDED poll of the DMA1 busy
    bit (CNT_H bit 15) until it clears.  The poll REQUIRES the Step 10c
    fix: the Bus must return the LIVE CNT_H (busy cleared after the
    transfer ran) -- a stale MMIO-registry read would spin to the budget.
  * Every 16th iteration: FIFO_B reset pulse (SOUNDCNT_H bit 15 rising
    edge).  Every 32nd: master-enable toggle (SOUNDCNT_X 0 -> 0x80, which
    also resets the FIFOs).  Both interleave with in-flight DMA arming.
  * VICTORY (after 200 iterations): FIFO_B reset + disable, then PSG CH3
    plays the 512 Hz F0-pattern tone -- a distinctive WAV tail that only
    appears if the loop completed.
  * FAIL (poll timeout): 16 x 0xFA direct pushes to FIFO_B = a signature
    burst in trace + WAV, then an endless spin.

Iteration progress is pinned three ways: the EWRAM counter word (MEM W
trace event per iteration), the varied first FIFO sample (0x40+iter), and
the victory/fail audio signature.  Goldens: trace log, PNG (blank backdrop
-- no PPU use), WAV.

ROM layout (0x800):
  0x000  b main
  0x0A0  cartridge header (title GBAFIFOS, code AGFS, fixed 0x96, checksum)
  0x0C0  main (init + stress loop + victory/fail)

Encodings derived with keystone (ARM mode); every data-processing immediate
is validated against the ARM "8-bit rotated-even" rule before assembly, and
the first main instruction is re-checked at its expected offset afterwards.
"""
import sys
sys.path.insert(0, '/workspace/.local/lib/python3.12/site-packages')
import keystone

ROM_SIZE = 0x800
OUT = "/workspace/gta-rust/crates/gba-tests/data/fifo_stress.gba"
MAIN_OFF = 0xC0
ITERS = 200

def imm_encodable(imm):
    """ARM data-processing immediate: 8-bit value rotated RIGHT by an even
    amount.  imm is encodable iff rol32(imm, r) <= 0xFF for some even r."""
    for r in range(0, 32, 2):
        v = imm if r == 0 else ((imm << r) | (imm >> (32 - r))) & 0xFFFFFFFF
        if v <= 0xFF:
            return True
    return False

def build_asm():
    lines = []
    a = lines.append
    a(".org 0x08000000")
    a("    b main")
    a(".org 0x080000C0")
    a("main:")
    # ---- pointers -------------------------------------------------------
    a("    mov  r0, #0x04000000          @ IO base")
    a("    add  r9, r0, #0xBC            @ DMA1 block: SAD +0, DAD +4, CNT_L +8, CNT_H +0xA")
    a("    mov  r4, #0x02000000          @ EWRAM: counter @ +0, sample buffer @ +0x100")
    a("    add  r5, r4, #0x100           @ DMA source buffer pointer")
    # ---- sound master on ---------------------------------------------------
    a("    mov  r1, #0x80")
    a("    strh r1, [r0, #0x84]          @ SOUNDCNT_X: master ON")
    # ---- TM0: reload 0xFF00 -> overflow every 256 cycles, F/1, start ------
    # TM0CNT_L (0x4000100) and TM0CNT_H (0x4000102) are contiguous: ONE
    # 32-bit write sets reload (low half) + control (high half).  (keystone
    # rejects STRH immediates >= 0x100 -- the word form sidesteps that.)
    a("    mov  r1, #0xFF00")
    a("    mov  r2, #0x80")
    a("    lsl  r2, r2, #16              @ ctrl: start (bit 7), F/1, no IRQ")
    a("    orr  r1, r1, r2               @ 0x0080FF00")
    a("    str  r1, [r0, #0x100]         @ TM0CNT_L/H: reload=0xFF00, start")
    # ---- SOUNDCNT_H: FIFO B on TM0, enable RIGHT, volume 100% -------------
    a("    mov  r1, #0x1000")
    a("    orr  r1, r1, #0x8             @ 0x1008: bit12 B-enable-R, bit3 B-vol-100%")
    a("    strh r1, [r0, #0x82]")
    # ---- DMA source buffer: 16 bytes of 0x10 -------------------------------
    a("    mov  r2, #0x10")
    for i in range(16):
        a(f"    strb r2, [r5, #{i}]")     # 12-bit STRB offsets: no rotation rule
    # ---- DMA1 setup (CNT_H re-armed every iteration) -----------------------
    a("    str  r5, [r9]                 @ SAD1 = sample buffer")
    a("    mov  r1, #0x04000000")
    a("    orr  r1, r1, #0xA4            @ 0x040000A4 = FIFO_B port")
    a("    str  r1, [r9, #4]             @ DAD1 = FIFO_B (dest FIXED)")
    a("    mov  r1, #4")
    a("    strh r1, [r9, #8]             @ CNT_L1 = 4 -> 4 x 32-bit = 16 bytes (CNT_L = transfers)")
    # ---- iteration counter (trace-pinned progress) -------------------------
    a("    mov  r6, #0                   @ iter = 0")
    a("    str  r6, [r4]                 @ counter = 0")
    # ---- stress loop --------------------------------------------------------
    a("loop:")
    a("    mov  r10, r6")
    a("    add  r10, r10, #0x40          @ sample byte = 0x40 + iter")
    for _ in range(8):
        a("    strb r10, [r0, #0xA4]         @ direct FIFO_B push (8-bit path)")
    a("    strb r10, [r5]                @ vary first DMA sample per iteration")
    a("    mov  r1, #0xB400")
    a("    orr  r1, r1, #0x40            @ 0xB440: enable|special|32-bit|dest-fixed")
    a("    strh r1, [r9, #0xA]           @ CNT_H1: 0->1 edge -> queued (special)")
    a("    mov  r7, #0x1000              @ poll bound 4096")
    a("poll:")
    a("    ldrh r1, [r9, #0xA]           @ CNT_H1 LIVE read-back (Step 10c fix)")
    a("    tst  r1, #0x8000              @ busy?")
    a("    beq  poll_done")
    a("    subs r7, r7, #1")
    a("    bne  poll")
    a("    b    fail                     @ timeout -> fail signature")
    a("poll_done:")
    a("    add  r6, r6, #1")
    a("    str  r6, [r4]                 @ counter = iter (MEM W trace event)")
    # reset pulse every 16th iteration: (iter & 0xF) == 9
    a("    and  r11, r6, #0xF")
    a("    cmp  r11, #9")
    a("    bne  no_pulse")
    a("    mov  r1, #0x9000")
    a("    orr  r1, r1, #0x8             @ 0x9008: bit15 rising edge -> FIFO_B reset")
    a("    strh r1, [r0, #0x82]")
    a("    mov  r1, #0x1000")
    a("    orr  r1, r1, #0x8             @ 0x1008: bit15 clear (no second edge)")
    a("    strh r1, [r0, #0x82]")
    a("no_pulse:")
    # master toggle every 32nd iteration: (iter & 0x1F) == 23
    a("    and  r11, r6, #0x1F")
    a("    cmp  r11, #0x17")
    a("    bne  no_toggle")
    a("    mov  r1, #0")
    a("    strh r1, [r0, #0x84]          @ SOUNDCNT_X = 0: master OFF (FIFOs reset)")
    a("    mov  r1, #0x80")
    a("    strh r1, [r0, #0x84]          @ master ON again")
    a("no_toggle:")
    a(f"    cmp  r6, #{ITERS}")
    a("    blo  loop")
    a("    b    victory")
    # ---- fail path: 16 x 0xFA burst, then spin ------------------------------
    a("fail:")
    a("    mov  r10, #0xFA")
    for _ in range(16):
        a("    strb r10, [r0, #0xA4]         @ FAIL signature burst")
    a("fail_spin:")
    a("    b fail_spin")
    # ---- victory: CH3 512 Hz tone (only if the loop completed) --------------
    a("victory:")
    a("    mov  r1, #0x8000")
    a("    orr  r1, r1, #0x2             @ 0x8002: bit15 edge -> FIFO_B reset")
    a("    strh r1, [r0, #0x82]")
    a("    mov  r1, #0x2")
    a("    strh r1, [r0, #0x82]          @ SOUNDCNT_H = 0x0002: PSG 100%, FIFO B off")
    a("    mov  r1, #0x40")
    a("    strh r1, [r0, #0x70]          @ NR30: bank 1 selected, not playing")
    a("    mov  r9, #0xF0")
    a("    add  r10, r0, #0x90           @ wave RAM")
    for i in range(16):
        a(f"    strb r9, [r10, #{i}]          @ wave byte {i} (digits F,0,F,0,...)")
    a("    mov  r1, #0x80")
    a("    strh r1, [r0, #0x70]          @ NR30: bank 0, PLAYING")
    a("    mov  r1, #0x2000")
    a("    strh r1, [r0, #0x72]          @ NR31/32: volume 100%")
    a("    mov  r1, #0")
    a("    strh r1, [r0, #0x74]          @ NR33/34: rate index 0 -> 512 Hz square")
    a("    mov  r1, #0xFF00")
    a("    mov  r2, #0x77")
    a("    orr  r1, r1, r2               @ 0xFF77: VICTORY marker (SOUNDCNT_L)")
    a("    strh r1, [r0, #0x80]")
    a("vspin:")
    a("    b vspin")
    return "\n".join(lines) + "\n"

def main():
    asm = build_asm()
    # Pre-validate EVERY data-processing immediate (mov/orr/and/cmp/tst/add/
    # sub/bic/mvn...) against the ARM rotate rule.
    import re
    n_imm = 0
    dp = r"\b(mov|movw|orr|and|bic|eor|add|sub|cmp|cmn|tst|teq|mvn)\s+\w+\s*(?:,\s*\w+\s*)?,?\s*#(0x[0-9A-Fa-f]+|\d+)"
    for m in re.finditer(dp, asm):
        imm = int(m.group(2), 0)
        assert imm_encodable(imm), f"DP immediate {hex(imm)} not ARM-encodable: {m.group(0)}"
        n_imm += 1

    ks = keystone.Ks(keystone.KS_ARCH_ARM, keystone.KS_MODE_ARM)
    enc, count = ks.asm(asm, addr=0x08000000)
    assert enc is not None and count > 0, "keystone assembly failed"

    rom = bytearray(ROM_SIZE)
    assert len(enc) <= MAIN_OFF + 0x400, "code overruns ROM"
    rom[0:len(enc)] = enc
    rom[0x00:0x04] = enc[0:4]              # boot vector: b main

    # Re-check the first main instruction sits exactly at MAIN_OFF.
    probe, _ = ks.asm("    mov  r0, #0x04000000", addr=0x080000C0)
    assert probe is not None
    assert bytes(rom[MAIN_OFF:MAIN_OFF+4]) == bytes(probe[0:4]), \
        f"main not at {MAIN_OFF:#x}: got {bytes(rom[MAIN_OFF:MAIN_OFF+4]).hex()}"

    # cartridge header
    title = b"GBAFIFOS" + b"\x00" * 4      # EXACTLY 12 bytes (header field)
    assert len(title) == 12
    rom[0xA0:0xAC] = title
    rom[0xAC:0xAE] = b"AG"
    rom[0xAE:0xB0] = b"FS"
    rom[0xB2] = 0x96
    s = sum(rom[0xA0:0xBD])
    rom[0xBD] = ((~s + 1) & 0xFF)

    assert len(rom) == ROM_SIZE, f"ROM shrank to {len(rom)} (slice-size bug)"
    with open(OUT, "wb") as f:
        f.write(rom)

    chk_ok = (rom[0xBD] == ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF))
    print(f"gen_fifo_stress: wrote {OUT}")
    print(f"  {count} instructions ({len(enc)} bytes), {n_imm} DP-imms verified")
    print(f"  title={title.split(bytes(1))[0].decode()!r} fixed=0x{rom[0xB2]:02X} checksum_ok={chk_ok}")

if __name__ == "__main__":
    main()
