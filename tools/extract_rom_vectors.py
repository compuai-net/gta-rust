#!/usr/bin/env python3
"""Extract the SWITESTS ROM's Div test vectors at runtime and emit a Rust table.

Pipeline:
  1. Build the capture probe:
       RUSTUP_HOME=/workspace/rust cargo build --release -p gba-core \
           --example romvec_capture
  2. Run it against the test ROM (title "SWITESTS"):
       ./target/release/examples/romvec_capture switests.gba 900 > capture.txt
     The probe hooks the instruction trace inside the ROM's Div runner
     (0x08001428): hook @ 0x080014a0 (post-ldm) yields the (a, b) inputs,
     hook @ 0x080014b4 (post-svc) yields the measured (q, r).
  3. Parse + dedupe + emit:
       python3 tools/extract_rom_vectors.py capture.txt [--rust out.rs] [--json out.json]

The emitted table feeds crates/gba-tests/tests/swi_rom_vectors.rs, which
checks gba-core's svc_div against INDEPENDENTLY derived retail semantics
for every (a, b) the ROM itself tests.

Usage: extract_rom_vectors.py <capture.txt> [--rust FILE] [--json FILE]
"""
import json
import re
import sys


def parse(capture_path):
    pairs = []
    cur = None
    pat_vec = re.compile(r"\d+ VEC a=([0-9a-f]{8}) b=([0-9a-f]{8})")
    pat_meas = re.compile(r"\d+ MEAS q=([0-9a-f]{8}) r=([0-9a-f]{8})")
    for ln in open(capture_path):
        m = pat_vec.match(ln)
        if m:
            cur = (int(m.group(1), 16), int(m.group(2), 16))
            continue
        m = pat_meas.match(ln)
        if m and cur is not None:
            pairs.append((cur[0], cur[1], int(m.group(1), 16), int(m.group(2), 16)))
            cur = None
    return pairs


def main():
    args = sys.argv[1:]
    if not args:
        print(__doc__)
        sys.exit(1)
    capture = args[0]
    rust_out = json_out = None
    if "--rust" in args:
        rust_out = args[args.index("--rust") + 1]
    if "--json" in args:
        json_out = args[args.index("--json") + 1]

    pairs = parse(capture)
    uniq = {}
    for a, b, q, r in pairs:
        uniq.setdefault((a, b), (q, r))
    items = sorted(uniq)
    print(f"parsed {len(pairs)} measured pairs, {len(items)} unique (a, b) vectors")

    if json_out:
        json.dump(
            [{"a": a, "b": b, "q": uniq[(a, b)][0], "r": uniq[(a, b)][1]} for a, b in items],
            open(json_out, "w"),
            indent=0,
        )
        print(f"wrote {json_out}")

    if rust_out:
        lines = []
        line = "    "
        for a, b in items:
            entry = f"(0x{a:08X}, 0x{b:08X})"
            if len(line) + len(entry) + 2 > 100:
                lines.append(line.rstrip())
                line = "    "
            line += entry + ", "
        lines.append(line.rstrip().rstrip(","))
        table = (
            f"// {len(items)} unique (a, b) pairs extracted from the SWITESTS ROM\n"
            "const ROM_VECS: &[(u32, u32)] = &[\n" + "\n".join(lines) + "\n];\n"
        )
        open(rust_out, "w").write(table)
        print(f"wrote {rust_out}")


if __name__ == "__main__":
    main()
