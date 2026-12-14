#!/usr/bin/env python3
"""Generate tests/roms/cart_{sram,flash,eeprom}.gba -- Step-11 acceptance artefacts.

Plan Step 11 acceptance: "SRAM game saves persist", "Flash save/load
round-trip", "EEPROM save -> restart -> load".  Each ROM exercises one save
media end-to-end and paints a Mode-3 result banner:

  * GREEN  (0x03E0) : wrote + verified the pattern this run  ("SAVE OK")
  * BLUE   (0x001F) : pattern already present from a previous run's .sav
                      ("PERSIST") -- only reachable when a .sav was loaded
  * RED    (0x7C00) : verification failed

Below the banner, eight 30x60 bars show the 8-byte pattern as RGB555 colours.

Media protocols (GBATEK "GBA Cart Backup"):
  SRAM   : CARTCNT(0x040000F8)=1 unlock, byte writes to 0x0E000000, readback.
  Flash  : CFI chip-erase (AA/55/80 + AA/55/10), byte-program (AA/55/A0 + data),
           readback.  Command addresses 0x5555/0x2AAA exceed the ARM 12-bit
           immediate-offset limit, so they are built in registers.
  EEPROM : DMA3 bitstream to 0x0DFFFF00 -- write request "10"+addr(6)+64 data
           bits (MSB first)+"0", read request "11"+addr+"0", pull 68-bit
           response (4 ignore + 64 data), parse to bytes, verify.

A second run over the same .sav must paint BLUE (persistence).  run-tests.sh
uses a fresh temp .sav, so the recorded golden is the GREEN (save) state.
"""
import sys, re
sys.path.insert(0, '/workspace/.local/lib/python3.12/site-packages')
import keystone

ROM_SIZE = 0x1000
MAIN_OFF = 0xC0
PATOFF   = 0x800          # 8 pattern bytes
BAROFT   = 0x810          # 8 bar colours (RGB555 halfwords)

PATTERN = [3, 20, 37, 54, 71, 88, 105, 122]
def bar_color(b):
    r5 = b & 0x1F; g5 = (b >> 3) & 0x1F; b5 = (b >> 1) & 0x1F
    return b5 | (g5 << 5) | (r5 << 10)  # BGR555 packing
BARCOLORS = [bar_color(b) for b in PATTERN]
GREEN, RED, BLUE = 0x03E0, 0x7C00, 0x001F  # GBATEK BGR555: R=bits10-14, B=bits0-4

def rol32(v, r):
    return ((v << r) | (v >> (32 - r))) & 0xFFFFFFFF if r else v & 0xFFFFFFFF

def imm_encodable(imm):
    """ARM data-processing immediate: 8-bit value rotated right by an even
    amount.  Encodable iff rol32(imm, r) <= 0xFF for some even r."""
    for r in range(0, 32, 2):
        if rol32(imm, r) <= 0xFF:
            return True
    return False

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
        elif mn in ('str','strb','strh','ldrb','ldrh','ldr'):
            for v in imms:
                if v > 0xFFF:
                    bad.append((line, v))
    return bad

def assemble(asm):
    bad = validate(asm)
    if bad:
        for line, v in bad:
            print(f"gen_cart: INVALID immediate {hex(v)} in: {line}", file=sys.stderr)
        sys.exit(1)
    ks = keystone.Ks(keystone.KS_ARCH_ARM, keystone.KS_MODE_ARM)
    enc, count = ks.asm(asm, addr=0x08000000 + MAIN_OFF)
    if enc is None or count == 0:
        print("gen_cart: keystone assembly failed", file=sys.stderr)
        sys.exit(1)
    return bytes(enc), count

# --- shared drawing block (banner + 8 bars); ends with `b spin` --------------
DRAW = """
.Ldraw:
    mov r0, #0x06000000
    mov r1, #40
.Lban_row:
    mov r2, #0
    mov r3, r4
.Lban_px:
    strh r3, [r0, r2]
    add r2, r2, #2
    cmp r2, #480
    blt .Lban_px
    add r0, r0, #480
    sub r1, r1, #1
    cmp r1, #0
    bne .Lban_row
    mov r5, #0x08000000
    add r5, r5, #0x810
    mov r11, #48
    mov r8, r11, lsl #9
    mov r12, r11, lsl #5
    sub r8, r8, r12
    mov r9, #0x06000000
    add r10, r9, r8
    mov r6, #0
.Lbar_i:
    mov r3, r6, lsl #1
    ldrh r7, [r5, r3]
    mov r11, r6, lsl #6
    mov r12, r6, lsl #2
    sub r11, r11, r12
    add r8, r10, r11
    mov r11, #60
.Lbar_row:
    mov r12, #0
.Lbar_px:
    strh r7, [r8, r12]
    add r12, r12, #2
    cmp r12, #60
    blt .Lbar_px
    add r8, r8, #480
    sub r11, r11, #1
    cmp r11, #0
    bne .Lbar_row
    add r6, r6, #1
    cmp r6, #8
    blt .Lbar_i
    b spin
"""

# prologue: DISPCNT=3 (Mode 3), r8=pattern src, r9=CART base
PROLOGUE = """
main:
    mov r0, #0x04000000
    mov r1, #3
    strh r1, [r0]
    mov r8, #0x08000000
    add r8, r8, #0x800
    mov r9, #0x0E000000
"""

def build(title12, code_extra):
    asm = PROLOGUE + code_extra + DRAW + "spin:\n    b spin\n"
    enc, count = assemble(asm)
    rom = bytearray(ROM_SIZE)
    assert len(rom) == ROM_SIZE
    assert MAIN_OFF + len(enc) <= PATOFF, "code overruns into tables"
    rom[MAIN_OFF:MAIN_OFF + len(enc)] = enc
    # boot vector: b main  (main at 0x080000C0)
    rom[0x00:0x04] = (0xEA000000 | ((0xC0 // 4) - 2)).to_bytes(4, 'little')
    # cartridge header
    t = title12.encode() + b"\x00" * (12 - len(title12))
    assert len(t) == 12
    rom[0xA0:0xAC] = t
    rom[0xAC:0xB0] = b"AGCT"
    rom[0xB2] = 0x96
    s = sum(rom[0xA0:0xBD])
    rom[0xBD] = ((~s + 1) & 0xFF)
    # tables
    rom[PATOFF:PATOFF + 8] = bytes(PATTERN)
    for i, c in enumerate(BARCOLORS):
        rom[BAROFT + 2*i:BAROFT + 2*i + 2] = c.to_bytes(2, 'little')
    assert len(rom) == ROM_SIZE, f"ROM shrank to {len(rom)}"
    chk_ok = (rom[0xBD] == ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF))
    return bytes(rom), count, chk_ok

# ============================ SRAM ==========================================
SRAM_CODE = """
    @ persistence check: read 8 bytes, compare to pattern
    mov r10, #0
    mov r4, #0
.Lchk:
    ldrb r1, [r9, r10]
    ldrb r2, [r8, r10]
    cmp r1, r2
    bne .Lwrite
    add r10, r10, #1
    cmp r10, #8
    blt .Lchk
    mov r4, #0x001F
    b .Ldraw
.Lwrite:
    @ CARTCNT = 1 (unlock; emulator-only control, plan Step 11)
    mov r0, #0x04000000
    add r0, r0, #0xF8
    mov r1, #1
    strb r1, [r0]
    mov r10, #0
.Lwrt:
    ldrb r1, [r8, r10]
    strb r1, [r9, r10]
    add r10, r10, #1
    cmp r10, #8
    blt .Lwrt
    @ readback verify
    mov r10, #0
    mov r4, #0x03E0
.Lvfy:
    ldrb r1, [r9, r10]
    ldrb r2, [r8, r10]
    cmp r1, r2
    bne .Lfail
    add r10, r10, #1
    cmp r10, #8
    blt .Lvfy
    b .Ldraw
.Lfail:
    mov r4, #0x7C00
    b .Ldraw
"""

# ============================ FLASH =========================================
FLASH_CODE = """
    @ persistence check: raw read 8 bytes (no CFI command)
    mov r10, #0
.Lchk:
    ldrb r1, [r9, r10]
    ldrb r2, [r8, r10]
    cmp r1, r2
    bne .Lwrite
    add r10, r10, #1
    cmp r10, #8
    blt .Lchk
    mov r4, #0x001F
    b .Ldraw
.Lwrite:
    @ chip erase: AA/55/80 + AA/55/10
    bl unlock
    mov r0, #0x80
    bl cficmd
    bl unlock
    mov r0, #0x10
    bl cficmd
    @ poll erased (immediate in this emulator; bounded for safety)
    mov r2, #1000
.Lpoll:
    ldrb r0, [r9]
    cmp r0, #0xFF
    beq .Leraseok
    sub r2, r2, #1
    cmp r2, #0
    bne .Lpoll
    mov r4, #0x7C00
    b .Ldraw
.Leraseok:
    @ program 8 bytes (one CFI byte-write per byte)
    mov r10, #0
.Lprog:
    bl unlock
    mov r0, #0xA0
    bl cficmd
    ldrb r1, [r8, r10]
    strb r1, [r9, r10]
    add r10, r10, #1
    cmp r10, #8
    blt .Lprog
    @ readback verify
    mov r10, #0
    mov r4, #0x03E0
.Lvfy:
    ldrb r1, [r9, r10]
    ldrb r2, [r8, r10]
    cmp r1, r2
    bne .Lfail
    add r10, r10, #1
    cmp r10, #8
    blt .Lvfy
    b .Ldraw
.Lfail:
    mov r4, #0x7C00
    b .Ldraw
.Lunlock:
unlock:
    mov r1, #0x55
    mov r1, r1, lsl #8
    orr r1, r1, #0x55
    add r1, r9, r1
    mov r0, #0xAA
    strb r0, [r1]
    mov r2, #0x2A
    mov r2, r2, lsl #8
    orr r2, r2, #0xAA
    add r2, r9, r2
    mov r0, #0x55
    strb r0, [r2]
    bx lr
cficmd:
    mov r1, #0x55
    mov r1, r1, lsl #8
    orr r1, r1, #0x55
    add r1, r9, r1
    strb r0, [r1]
    bx lr
"""

# ============================ EEPROM ========================================
EEPROM_CODE = """
    @ EWRAM: buf1=0x02000000 (write bitstream, 73 hw), buf2=0x02000100 (read req),
    @        buf3=0x02000200 (response, 68 hw), out=0x02000300 (8 parsed bytes)
    @ Step A: read request row 0 (persistence check) + pull response + parse
    mov r0, #0x02000000
    add r0, r0, #0x100
    mov r1, #1
    strh r1, [r0]
    add r0, r0, #2
    strh r1, [r0]
    mov r1, #0
    add r0, r0, #2
    mov r2, #7
.Lz:
    strh r1, [r0]
    add r0, r0, #2
    sub r2, r2, #1
    cmp r2, #0
    bne .Lz
    @ DMA3: buf2 -> EEPWIN (9 halfwords)
    mov r4, #0x02000000
    add r4, r4, #0x100
    bl mk_eepwin
    mov r0, r4
    mov r1, r9
    mov r2, #9
    bl dma3
    @ DMA3: EEPWIN -> buf3 (68 halfwords)
    bl mk_eepwin
    mov r0, r9
    mov r1, #0x02000000
    add r1, r1, #0x200
    mov r2, #68
    bl dma3
    @ parse buf3[4..67] -> out
    bl parse
    @ compare out vs pattern
    mov r10, #0
.Lv:
    ldrb r1, [r11, r10]
    ldrb r2, [r8, r10]
    cmp r1, r2
    bne .Lfail
    add r10, r10, #1
    cmp r10, #8
    blt .Lv
    mov r4, #0x001F
    b .Ldraw
.Lfail:
    @ write path: build write bitstream (row 0, pattern MSB-first) + DMA3 + verify
    mov r3, #0x02000000
    mov r4, #1
    strh r4, [r3]
    add r3, r3, #2
    mov r4, #0
    strh r4, [r3]
    add r3, r3, #2
    mov r5, #6
.Laddr:
    strh r4, [r3]
    add r3, r3, #2
    sub r5, r5, #1
    cmp r5, #0
    bne .Laddr
    mov r6, #0
.Lbyte:
    ldrb r1, [r8, r6]
    mov r2, #8
.Lbit:
    mov r4, r1, lsr #7
    and r4, r4, #1
    strh r4, [r3]
    add r3, r3, #2
    mov r1, r1, lsl #1
    sub r2, r2, #1
    cmp r2, #0
    bne .Lbit
    add r6, r6, #1
    cmp r6, #8
    blt .Lbyte
    mov r4, #0
    strh r4, [r3]
    @ DMA3: buf1 -> EEPWIN (73 halfwords)
    mov r4, #0x02000000
    bl mk_eepwin
    mov r0, r4
    mov r1, r9
    mov r2, #73
    bl dma3
    @ poll ready (bit0 of a window read == 1)
    bl mk_eepwin
    mov r2, #1000
.Lpoll:
    ldrh r0, [r9]
    tst r0, #1
    bne .Lready
    sub r2, r2, #1
    cmp r2, #0
    bne .Lpoll
    mov r4, #0x7C00
    b .Ldraw
.Lready:
    @ re-read + verify
    mov r0, #0x02000000
    add r0, r0, #0x100
    mov r1, #1
    strh r1, [r0]
    add r0, r0, #2
    strh r1, [r0]
    mov r1, #0
    add r0, r0, #2
    mov r2, #7
.Lz2:
    strh r1, [r0]
    add r0, r0, #2
    sub r2, r2, #1
    cmp r2, #0
    bne .Lz2
    mov r4, #0x02000000
    add r4, r4, #0x100
    bl mk_eepwin
    mov r0, r4
    mov r1, r9
    mov r2, #9
    bl dma3
    bl mk_eepwin
    mov r0, r9
    mov r1, #0x02000000
    add r1, r1, #0x200
    mov r2, #68
    bl dma3
    bl parse
    mov r10, #0
    mov r4, #0x03E0
.Lv2:
    ldrb r1, [r11, r10]
    ldrb r2, [r8, r10]
    cmp r1, r2
    bne .Lfail2
    add r10, r10, #1
    cmp r10, #8
    blt .Lv2
    b .Ldraw
.Lfail2:
    mov r4, #0x7C00
    b .Ldraw

@ --- helpers (r9 = EEPWIN 0x0DFFFF00 set by caller; r11 = out ptr) ---
mk_eepwin:
    mov r9, #0x0E
    mov r9, r9, lsl #24
    sub r9, r9, #0x100
    bx lr
dma3:
    @ r0=src, r1=dst, r2=transfers
    mov r3, #0x04000000
    add r3, r3, #0xD4
    str r0, [r3]
    add r3, r3, #4
    str r1, [r3]
    add r3, r3, #4
    @ hardware/mGBA semantics: CNT_L IS the transfer number (0 = max);
    @ store r2 directly -- no -1 (that encoded the removed cntL+1 bug).
    strh r2, [r3]
    add r3, r3, #2
    mov r2, #0x8000
    strh r2, [r3]
    bx lr
parse:
    @ buf3+8 (skip 4 ignore halfwords) -> out (0x02000300), 8 bytes
    mov r0, #0x02000000
    add r0, r0, #0x200
    add r0, r0, #8
    mov r1, #0x02000000
    add r1, r1, #0x300
    mov r11, r1
    mov r2, #0
    mov r3, #0
    mov r4, #0
.Lasm:
    ldrh r5, [r0]
    and r5, r5, #1
    mov r3, r3, lsl #1
    orr r3, r3, r5
    add r4, r4, #1
    add r0, r0, #2
    cmp r4, #8
    blt .Lasm
    strb r3, [r1]
    add r1, r1, #1
    add r2, r2, #1
    mov r3, #0
    mov r4, #0
    cmp r2, #8
    blt .Lasm
    bx lr
"""

def main():
    outdir = "/workspace/gta-rust/crates/gba-tests/data/"
    jobs = [
        ("cart_sram.gba",   "GBACSRAM", SRAM_CODE),
        ("cart_flash.gba",  "GBACFLASH", FLASH_CODE),
        ("cart_eeprom.gba", "GBACEEP", EEPROM_CODE),
    ]
    for fname, title, code in jobs:
        rom, count, chk = build(title, code)
        with open(outdir + fname, "wb") as f:
            f.write(rom)
        print(f"gen_cart: wrote {fname}: {count} instr ({len(code)} asm bytes... "
              f"code={MAIN_OFF+0:#x}), title={title!r} checksum_ok={chk} size={len(rom)}")

if __name__ == "__main__":
    main()
