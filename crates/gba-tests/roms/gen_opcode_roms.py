#!/usr/bin/env python3
"""Build all thematic opcode-test ROMs (one per instruction class).

Each ROM is bootable BIOS-less and self-checking: a mode-3 report renders
a traffic-light per group plus a per-case verdict strip. Build:
    python3 gen_opcode_roms.py
Run one:
    gba-cli --rom data/opcode_arm_dp.gba --frames 120 --png out.png
"""
import sys, os
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from _lib import build_rom
from _cases_themes import THEMES, theme_cases

DATA = "/workspace/gta-rust/crates/gba-tests/data"

def main():
    for fname, title, cart, groups in THEMES:
        cases, local_groups = theme_cases(groups)
        rom, slen, cend = build_rom(cases, local_groups, title, cart)
        out = os.path.join(DATA, fname)
        with open(out, "wb") as f:
            f.write(rom)
        chk = rom[0xBD] == ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF)
        print(f"{fname}: {len(cases)} cases, {len(local_groups)} groups, "
              f"support={slen}B cells_end={cend:#x} checksum_ok={chk}")

if __name__ == "__main__":
    main()
