#!/usr/bin/env python3
"""Generate tests/roms/dma3stream.gba -- Step-09 acceptance artefacts (a)+(b).

Plan Step 09 acceptance:
  (a) "DMA-driven Mode 3 streaming homebrew runs."
  (b) "HBlank-VBlank IRQ test ROM: handler cadence matches dot timing."

Design
------
Mode 3 (240x160 15-bit bitmap at VRAM 0x06000000, 480 B/line) is streamed
line-by-line with HBlank-timed DMA -- the classic GBA technique:

  * Boot fills row 0 with an IMMEDIATE 32-bit DMA (120 words = 240 px).
  * IE = VBlank|HBlank, DISPSTAT bits 3+4 enable the two IRQs, IME=1.
  * On every VISIBLE-line HBlank IRQ the handler reads its EWRAM line
    counter (deterministic -- no LY-polling timing dependence), and if
    lineCnt < 159 arms DMA0 (HBlank timing, 32-bit, 120 transfers,
    dest-increment) to copy image row lineCnt+1 from the cart to
    VRAM row lineCnt+1.  The PPU runs HBlank-timed DMA in beginHBlank
    BEFORE renderLine(line), so the freshly copied row is what line
    lineCnt+1 renders -- one line of latency, exactly like real games.
  * lineCnt is reset by the VBlank IRQ (once per frame, at the line
    159->160 boundary).  Cadence per frame: 159 arm sequences (lines
    0..158) + 1 VBlank reset; the golden trace shows every CNT_H0 write.
  * Row 0 (filled at boot) + rows 1..159 (HBlank DMA) = the full image.

Image: per-pixel gradient r=(x>>3), g=(y>>3), b=((x>>4)^(y>>4)) -- a
rainbow checker that makes every DMA'd 32-bit word (2 px) visible.

ROM layout (0x13800):
  0x000    b main
  0x0A0    cartridge header (title GBADMA3S, code AGB3, fixed 0x96, cks)
  0x300    image: 160 rows x 480 B = 0x12C00 (ends 0x12F00)
  0x13000  main + irq handler

Encodings: keystone (ARM), single .org session; every data-processing
immediate validated against the ARM "8-bit rotated-even" rule before
assembly (the Mode-3 0xFFFF lesson); MOV-imm words re-decoded after
assembly -- same harness as gen_scroll_test.py / gen_timer_scroll_test.py.
"""
import sys, re
sys.path.insert(0, '/workspace/.local/lib/python3.12/site-packages')
import keystone

ROM_SIZE = 0x13800
IMG_OFF  = 0x300
MAIN2_OFF = 0x13000          # offset within the ROM image (cart = 0x08000000+off)
OUT = "/workspace/gta-rust/crates/gba-tests/data/dma3stream.gba"

W, H = 240, 160

def build_image():
    img = bytearray()
    for y in range(H):
        for x in range(W):
            r = (x >> 3) & 31
            g = (y >> 3) & 31
            b = ((x >> 4) ^ (y >> 4)) & 31
            img += ((r | (g << 5) | (b << 10))).to_bytes(2, 'little')
    assert len(img) == W * H * 2 == 0x12C00
    return bytes(img)

BOOT = """
boot:
    b     main
"""

MAIN2 = """
main:
    @ ---- 1. row 0 via IMMEDIATE 32-bit DMA0 (0x08000300 -> 0x06000000) ----
    mov   r0, #0x04000000
    add   r1, r0, #0xB0         @ DMA0 register block
    mov   r2, #0x08000000
    add   r2, r2, #0x300        @ image row 0
    str   r2, [r1]              @ SAD0
    mov   r2, #0x06000000
    str   r2, [r1, #4]          @ DAD0 (FB row 0)
    mov   r2, #120
    strh  r2, [r1, #8]          @ CNT_L0 = 120 -> 120 x 32-bit = 240 px (CNT_L = transfers)
    mov   r2, #0x8400           @ enable + immediate + 32-bit
    strh  r2, [r1, #0xA]        @ CNT_H0 -> runs synchronously on the edge
    @ ---- 2. lineCnt = 0 (EWRAM 0x02000100) ----
    mov   r0, #0x02000000
    add   r2, r0, #0x100
    mov   r1, #0
    strh  r1, [r2]
    @ ---- 3. DISPCNT = 3 (Mode 3) ----
    mov   r0, #0x04000000
    mov   r1, #3
    strh  r1, [r0]
    @ ---- 4. DISPSTAT = 0x18: VBlank IRQ (bit3) + HBlank IRQ (bit4) ----
    add   r2, r0, #4
    mov   r1, #0x18
    strh  r1, [r2]
    @ ---- 5. IE = VBlank(0)|HBlank(1) ----
    add   r2, r0, #0x200
    mov   r1, #3
    strh  r1, [r2]
    @ ---- 6. IME = 1 ----
    add   r2, r2, #8
    mov   r1, #1
    strh  r1, [r2]
    @ ---- 7. install IRQ handler ptr at IWRAM 0x03007FFC ----
    mov   r1, #0x03000000
    mov   r2, #0x7F00
    add   r1, r1, r2
    add   r1, r1, #0xFC
    adr   r2, irq
    str   r2, [r1]
spin:
    b     spin
irq:
    @ r0-r3 scratch (the shim trampoline saves/restores r0-r3).
    mov   r0, #0x04000000
    add   r2, r0, #0x200
    add   r2, r2, #2            @ IF
    ldrh  r3, [r2]
    tst   r3, #1
    bne   .Lvb
    tst   r3, #2
    beq   .Ldone                 @ neither bit: nothing to do
    @ ---- HBlank path: fill row lineCnt+1 ----
    mov   r0, #0x02000000
    add   r2, r0, #0x100         @ &lineCnt
    ldrh  r1, [r2]
    cmp   r1, #159
    bge   .Lhinc
    add   r1, r1, #1             @ row = lineCnt+1
    mov   r5, r1, lsl #9         @ row*512
    mov   r6, r1, lsl #5         @ row*32
    sub   r5, r5, r6             @ r5 = row*480
    mov   r3, #0x08000000
    add   r3, r3, #0x300
    add   r3, r3, r5             @ SAD = image + row*480
    mov   r4, #0x06000000
    add   r4, r4, r5             @ DAD = FB + row*480
    mov   r0, #0x04000000
    add   r7, r0, #0xB0          @ DMA0 block
    str   r3, [r7]
    str   r4, [r7, #4]
    mov   r3, #120
    strh  r3, [r7, #8]          @ CNT_L0 = 120 (CNT_L = transfers)
    mov   r3, #0xA400            @ enable + HBlank timing + 32-bit
    strh  r3, [r7, #0xA]
.Lhinc:
    ldrh  r1, [r2]
    add   r1, r1, #1
    strh  r1, [r2]               @ lineCnt++ (every visible-line HBlank)
    mov   r0, #0x04000000
    add   r2, r0, #0x200
    add   r2, r2, #2             @ IF
    mov   r3, #2
    strh  r3, [r2]               @ clear HBlank IF (write-1)
    bx    lr
.Lvb:
    @ ---- VBlank path: reset the line counter ----
    mov   r0, #0x02000000
    add   r2, r0, #0x100
    mov   r1, #0
    strh  r1, [r2]               @ lineCnt = 0
    mov   r0, #0x04000000
    add   r2, r0, #0x200
    add   r2, r2, #2             @ IF
    mov   r3, #1
    strh  r3, [r2]               @ clear VBlank IF (write-1)
.Ldone:
    bx    lr
"""

def valid_imm(imm):
    """ARM data-processing immediate: 8-bit value rotated right by an EVEN amount."""
    for s in range(0, 32, 2):
        for v in range(256):
            if ((v >> s) | (v << (32 - s))) & 0xFFFFFFFF == imm:
                return True
    return False

def extract_immediates(asm):
    out = []
    for line in asm.splitlines():
        line = line.strip()
        if not line or line.endswith(':'):
            continue
        code = line.split('@')[0]
        m = re.match(r'^(mov|add|subs|cmp|tst|movt|mvn|and|orr|eor)\s+(r\d+|pc)\s*,\s*(r\d+\s*,\s*)?(lsl\s*#?\d+\s*,\s*)?(.+)$', code)
        if not m:
            continue
        op = m.group(1)
        rest = m.group(5)
        if re.search(r'\[', rest):
            continue
        for imm in re.findall(r'#(0x[0-9a-fA-F]+|\d+)', rest):
            out.append((op, line, int(imm, 0)))
    return out

def main():
    bad = []
    for op, line, imm in extract_immediates(BOOT + MAIN2):
        if not valid_imm(imm):
            bad.append((op, line.strip(), hex(imm)))
    if bad:
        print("gen_dma3stream: INVALID immediates:", bad, file=sys.stderr)
        sys.exit(1)

    ks = keystone.Ks(keystone.KS_ARCH_ARM, keystone.KS_MODE_ARM)
    ASM = (".org 0x08000000\n" + BOOT
           + ".org 0x08000018\n" + "    b     .\n"   # unused cart IRQ slot (vectors live in the shim)
           + ".org 0x08013000\n" + MAIN2)
    e_img, n_img = ks.asm(ASM, addr=0x08000000)
    if e_img is None:
        print("gen_dma3stream: assembly FAILED", file=sys.stderr)
        sys.exit(1)
    img = bytearray(e_img)
    w0 = int.from_bytes(img[0:4], 'little')
    if (w0 >> 24) != 0xEA:
        print("gen_dma3stream: boot vector missing", file=sys.stderr)
        sys.exit(1)
    for i in list(range(0x04, 0x18, 4)) + list(range(0x1C, 0xA0, 4)):
        if any(img[i:i + 4]):
            print(f"gen_dma3stream: non-zero gap at +{i:#x}", file=sys.stderr)
            sys.exit(1)
    # main2 region must fit below the ROM end and not overlap the image
    if len(img) - MAIN2_OFF > 0x800 or IMG_OFF + 0x12C00 > MAIN2_OFF:
        print("gen_dma3stream: main2/image overlap or too large", file=sys.stderr)
        sys.exit(1)

    rom = bytearray(ROM_SIZE)
    # the assembled img spans 0x000..0x1314C contiguously (keystone pads the
    # .org gaps with zeros); the image blob lives at 0x300 INSIDE that span,
    # so write the code first, then overwrite the blob region with the image.
    rom[0:len(img)] = img
    rom[IMG_OFF:IMG_OFF + 0x12C00] = build_image()
    rom[0xA0:0xAC] = b"GBADMA3S\x00\x00\x00\x00"  # 12 B title exactly
    rom[0xAC:0xB0] = b"AGB3"
    rom[0xB0:0xB2] = b"\x00\x00"
    rom[0xB2] = 0x96
    s = sum(rom[0xA0:0xBD])
    rom[0xBD] = ((~s + 1) & 0xFF)
    # gap checks: everything outside {boot code, header (0xA0-0xBD), image,
    # main2} is zero.  NOTE: the header checksum lives at 0xBD, so the
    # header->image gap starts at 0xBE.
    assert all(rom[i] == 0 for i in range(0x1C, 0xA0))          # boot->header gap
    assert all(rom[i] == 0 for i in range(0xBE, IMG_OFF))       # header->image gap
    assert all(rom[i] == 0 for i in range(IMG_OFF + 0x12C00, MAIN2_OFF))  # image->main2 gap
    assert all(rom[i] == 0 for i in range(MAIN2_OFF + len(img) - MAIN2_OFF, ROM_SIZE))

    with open(OUT, "wb") as f:
        f.write(rom)
    chk_ok = (rom[0xBD] == ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF))
    print(f"gen_dma3stream: wrote {OUT}")
    print(f"  {n_img} instrs, image {len(build_image())} B @0x{IMG_OFF:X}, ROM {ROM_SIZE:#x} B")
    print(f"  title={rom[0xA0:0xAC].split(bytes(1))[0].decode()!r} fixed=0x{rom[0xB2]:02X} checksum_ok={chk_ok}")

if __name__ == "__main__":
    main()
