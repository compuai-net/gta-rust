#!/usr/bin/env python3
"""Verify apu_selftest.gba: the ROM REPORTS its own verdict, this
checker compares what was reported against the GBATEK expectation.

Usage:
  python3 check_apu_selftest.py [run-dir]

Run the ROM first:
  gba_cli --rom crates\\gba-tests\\data\\apu_selftest.gba --frames 110 \\
          --wav <run-dir>\\apu_selftest.wav --trace <run-dir>\\apu_selftest.log

Oracle 1 (self-report): the trace's EWRAM writes to STATE = 0x02000300
  +0x00 count, +0x04 fail count, +0x08 first-fail id, +0x0C last-fail id,
  +0x14 fail count (driver verdict), +0x20..+0x58 result table
  (14 x u32), +0x80 magic 0x5E1F7E57.
  Expected: count=14, fail=0, all results=1, magic present.
  The CLI also exits non-zero when STATE+0x14 > 0 (driver verdict check).

Oracle 2 (audio, independent): the WAV must contain non-silent audio
  from the ROM's opening CH1 tone (first ~4 frames), then silence in
  the last 20 frames (all tests done, ROM spins).

Exit code 0 = all checks pass, 1 = mismatch, 2 = missing artefacts.
"""

import sys, os, struct, math, re

RUN_DIR = sys.argv[1] if len(sys.argv) > 1 else r"C:\CompuAI\apu-selftest-runs"
N_TESTS = 14
MAGIC = 0x5E1F7E57
STATE = 0x02000300

# Human-readable expectations, in test-id order (1-based).
TEST_NAMES = [
    "1  SOUNDCNT_X echo (master ON -> 0x80)",
    "2  SOUNDCNT_L echo (0x7FFF)",
    "3  CH1 CNT echo (NR12 0xF0F0)",
    "4  CH1 ON flag (SOUNDCNT_X 0x81)",
    "5  CH2 ON flag (SOUNDCNT_X 0x83)",
    "6  CH3 wave RAM read16 (0xCDAB)",
    "7  CH1 length expiry (length 63, flag ON)",
    "8  CH1 length flag OFF -> ON persists",
    "9  CH1 sweep overflow silences channel",
    "10 CH1 sweep shift 0 -> no sweep",
    "11 master OFF resets PSG state",
    "12 FIFO A write-only (readback 0)",
    "13 CH4 ON flag",
    "14 CH3 ON flag",
]

MEM_W_RE = re.compile(r"^MEM W addr=0x([0-9a-f]+) size=(\d) val=0x([0-9a-f]+)")


def read_wav(path):
    with open(path, "rb") as f:
        data = f.read()
    assert data[:4] == b"RIFF" and data[8:12] == b"WAVE", f"{path}: not a WAV"
    assert data[12:16] == b"fmt ", f"{path}: no fmt chunk"
    fmt_size = struct.unpack_from("<I", data, 16)[0]
    audio_fmt, chans, rate, _br, _ba, bits = struct.unpack_from("<HHIIHH", data, 20)
    assert audio_fmt == 1 and chans == 1 and bits == 16, f"{path}: unexpected fmt"
    off = 12 + 8 + fmt_size
    assert data[off:off + 4] == b"data", f"{path}: no data chunk at {off}"
    n = struct.unpack_from("<I", data, off + 4)[0] // 2
    samples = list(struct.unpack_from(f"<{n}h", data, off + 8))
    return rate, samples


def trace_ewram_words(log_path):
    """All EWRAM word writes (size=4) to the STATE window, in trace
    order: returns {addr: last_value}.  The ROM's final verdict wins.

    Trace format (bus.rs): MEM W addr=0x... size=4 val=0x... pc=0x...
    """
    vals = {}
    with open(log_path, encoding="utf-8", errors="replace") as f:
        for line in f:
            m = MEM_W_RE.match(line)
            if not m:
                continue
            addr = int(m.group(1), 16)
            if 0x02000300 <= addr < 0x02000400 and m.group(2) == "4":
                vals[addr] = int(m.group(3), 16)
    return vals


def peak(x):
    return max((abs(v) for v in x), default=0)


def rms(x):
    return math.sqrt(sum(v * v for v in x) / max(1, len(x)))


def main():
    wav = os.path.join(RUN_DIR, "apu_selftest.wav")
    log = os.path.join(RUN_DIR, "apu_selftest.log")
    for p in (wav, log):
        if not os.path.exists(p):
            print(f"MISSING {p} -- run gba_cli first")
            return 2

    results = []

    def check(name, ok, detail=""):
        results.append((ok, name, detail))
        print(f"  [{'PASS' if ok else 'FAIL'}] {name} {detail}")

    print("== Oracle 1: in-ROM self-report (EWRAM STATE) ==")
    vals = trace_ewram_words(log)
    count = vals.get(STATE)
    fail = vals.get(STATE + 0x04)
    first = vals.get(STATE + 0x08)
    last = vals.get(STATE + 0x0C)
    driver_fail = vals.get(STATE + 0x14)
    table = [vals.get(STATE + 0x20 + 4 * i) for i in range(N_TESTS)]
    magic = vals.get(STATE + 0x80)

    check("case count == 14", count == N_TESTS, f"(got {count})")
    check("fail count == 0", fail == 0, f"(got {fail})")
    check("driver verdict (STATE+0x14) == 0", driver_fail == 0,
          f"(got {driver_fail})")
    check("first-fail id == 0", first == 0, f"(got {first})")
    check("last-fail id == 0", last == 0, f"(got {last})")
    if magic is None:
        check("magic 0x5E1F7E57 written", False, "(missing)")
    else:
        check("magic 0x5E1F7E57 written", magic == MAGIC, f"(got {magic:#x})")
    for i, res in enumerate(table):
        check(TEST_NAMES[i], res == 1, f"(result={res})")

    print("== Oracle 2: audio (WAV) ==")
    rate, samples = read_wav(wav)
    per_frame = int(280896 / 350)
    head = samples[:4 * per_frame]          # opening CH1 tone
    tail = samples[-20 * per_frame:]        # after all tests (ROM spins)
    check("audio head non-silent (CH1 tone)", peak(head) > 1000 and rms(head) > 100,
          f"(peak={peak(head)}, rms={rms(head):.0f}, n={len(head)})")
    check("audio tail quiet after all tests", rms(tail) < 20,
          f"(rms={rms(tail):.1f}, n={len(tail)})")

    fails = [r for r in results if not r[0]]
    print(f"\n{len(results) - len(fails)}/{len(results)} checks pass")
    if fails:
        print("FAILING:")
        for _, name, detail in fails:
            print(f"  - {name} {detail}")
        return 1
    print("ALL CHECKS PASS -- ROM self-report agrees with GBATEK expectation")
    return 0


if __name__ == "__main__":
    sys.exit(main())
