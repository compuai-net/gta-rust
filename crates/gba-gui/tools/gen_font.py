#!/usr/bin/env python3
"""Generate an 8x10-cell ASCII bitmap font (32..126) from Inter TTF.
Each byte = one row, bit7 (0x80) = leftmost pixel. No cropping: every glyph
is drawn at a fixed baseline inside its cell."""
import sys
from PIL import Image, ImageFont, ImageDraw

TTF = "/workspace/fonts/inter41/extras/ttf/Inter-Medium.ttf"
SIZE = int(sys.argv[1]) if len(sys.argv) > 1 else 8
CELL_W, CELL_H = 8, 10
BASE = 8           # baseline row inside the cell (descenders may use row 8-9)
THRESH = 128
FIRST, LAST = 32, 126

font = ImageFont.truetype(TTF, SIZE)
cells = []
for c in range(FIRST, LAST + 1):
    cell = Image.new("L", (CELL_W, CELL_H), 255)
    ImageDraw.Draw(cell).text((0, BASE), chr(c), font=font, fill=0, anchor="ls")
    cells.append(cell)

def to_bytes(cell):
    px = cell.load()
    return [sum((0x80 >> x) for x in range(CELL_W) if px[x, y] < THRESH)
            for y in range(CELL_H)]

# preview at 4x
sample = "AVWWM@% 0123456789 r0=0x8000000 PC 08000000 CPSR DMA ch0"
pv = Image.new("RGB", (len(sample) * CELL_W * 4 + 8, CELL_H * 4 + 16), (16, 16, 24))
pd = ImageDraw.Draw(pv)
for i, ch in enumerate(sample):
    o = ord(ch) - FIRST
    if 0 <= o < len(cells):
        bb = to_bytes(cells[o])
        for y in range(CELL_H):
            for x in range(CELL_W):
                if bb[y] & (0x80 >> x):
                    pd.rectangle((8 + i*CELL_W*4 + x*4, 8 + y*4,
                                  8 + i*CELL_W*4 + x*4+3, 8 + y*4+3), fill=(220, 230, 240))
pv.save("/workspace/fontgen/preview.png")

lines = ["//! Auto-generated ASCII bitmap font (32..126), %dx%d cells." % (CELL_W, CELL_H),
         "//! Source: Inter Medium TTF size %d (gen_font.py). Bit7 = leftmost pixel." % SIZE,
         "pub const FONT_W: usize = %d;" % CELL_W,
         "pub const FONT_H: usize = %d;" % CELL_H,
         "pub const FONT_FIRST: u8 = %d;" % FIRST,
         "pub const FONT: [u8; %d] = [" % (len(cells) * CELL_H)]
flat = []
for cell in cells:
    flat.extend(to_bytes(cell))
for i in range(0, len(flat), 16):
    lines.append("    " + ", ".join("0x%02X" % b for b in flat[i:i+16]) + ",")
lines.append("];")
lines.append("")
lines.append("/// Glyph bitmap rows for a printable ASCII char (None outside 32..126).")
lines.append("pub fn font_glyph(c: u8) -> Option<&'static [u8; %d]> {" % CELL_H)
lines.append("    let o = c.checked_sub(FONT_FIRST)? as usize;")
lines.append("    if (o + 1) * FONT_H > FONT.len() {")
lines.append("        return None;")
lines.append("    }")
lines.append("    let s: &[u8] = &FONT[o * FONT_H..(o + 1) * FONT_H];")
lines.append("    Some(<&[u8; %d]>::try_from(s).ok()?)" % CELL_H)
lines.append("}")
open("/workspace/gta-rust/crates/gba-gui/src/font.rs", "w").write("\n".join(lines) + "\n")
print("font.rs written:", len(cells), "glyphs", CELL_W, "x", CELL_H, "size", SIZE)
