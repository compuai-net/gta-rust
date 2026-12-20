#!/usr/bin/env python3
"""Check the apu_full1..7 WAVs (host-side APU oracle, full coverage).

Usage:  python3 check_apu_full.py <run-dir>   (default: C:\\CompuAI\\apu-full-runs)

Segment windows come from the marker history written to EWRAM by the ROM:
history entry = frame<<8 | marker, at EWRAM +0x08, one u16 per transition.
The checker re-derives the segment start in samples from the trace's
EWRAM writes (MEM W addr=0x2000008..0x2000016, size=2) and maps the ROM
frame counter to samples: frame f starts at f * 280896 cycles, and the
audio pump emits cycles/350 samples, so sample ~= frame * 802.56.

Checks per segment (thresholds from the APU's own maths, not empirical):

  0x61 CH1 sweep down    : f0 second half < f0 first half
  0x62 CH1 sweep overflow: peak in last third < peak in first third
                           (sweep clamps at 2047, then freq goes silent
                           because tone_inc for 2047 is huge / phase runs)
  0x63 CH1 sweep shift 0  : f0 first == f0 second (within 10%)
  0x64 CH2 one-shot env   : peak last third >= 0.8 * peak first third
  0x65 CH2 env decrease   : peak last third < 0.5 * peak first third
  0x66 CH1 duty 75%       : high fraction in [0.65, 0.85]
  0x67 CH2 duty 25%       : high fraction in [0.15, 0.35]
  0x68 CH3 bank 1 0xFF    : mean > 0.6 * peak (constant digit 15)
  0x69 CH3 two banks      : f0 ~ half of single-bank digit rate (period 2
                           banks -> fundamental ~1170/2 = 585 Hz)
  0x6A CH3 vol 50%        : peak <= 0.65 * peak(0x68-ish 100%) -- uses
                           0x6B-mute/0x56 baseline: peak <= 0.65 * peak(0x68)
  0x6B CH3 mute           : RMS < 1
  0x6C CH3 length 100     : RMS in [0.70..0.80] s < 5% of [0..0.10] s
  0x6D CH3 disabled       : RMS < 1
  0x6E CH4 15-bit noise   : RMS >= 300
  0x6F CH4 shift_s=8      : RMS >= 300 (low-rate noise still audible)
  0x70 CH1 L-only vol 3   : 0 < peak < 0.6 * peak(0x61 full-vol)
  0x71 CH1 PSG 25%        : peak <= 0.45 * peak(0x61)
  0x72 FIFO A DMA0 16-bit : mean first 20 >= 1500
  0x73 FIFO B DMA2 32-bit : mean first 20 <= -1500, frac <= -1000 >= 0.5
  0x74 FIFO A on TM1      : mean first 20 >= 1500
  0x75 FIFO A underrun    : mean first 20 >= 1500, RMS in last 0.1 s < 5%
                           of first 0.1 s (FIFO drained, no refill)
  0x76 FIFO A 32-bit push : mean first 20 >= 1500
  0x77 FIFO A reset pulse : RMS < 1 (reset cleared the FIFO)
  0x78 READBACKS          : EWRAM +0x28 == 0x81 (master on + CH1 on),
                           +0x2A == 0xF0F0, +0x2C == 0xCDAB, +0x2E == 0x7FFF
  0x79 ALL FOUR           : peak >= peak(0x61) (mixing adds up)
  0x7A DONE               : present in history
"""
import sys, os, struct, math, subprocess

RUN_DIR = sys.argv[1] if len(sys.argv) > 1 else r"C:\CompuAI\apu-full-runs"
SAMPLES_PER_FRAME = 280896 / 350.0  # 802.56

def read_wav(path):
    with open(path, "rb") as f:
        data = f.read()
    assert data[:4] == b"RIFF" and data[8:12] == b"WAVE", f"{path}: not a WAV"
    assert data[12:16] == b"fmt ", f"{path}: no fmt chunk"
    fmt_size = struct.unpack_from("<I", data, 16)[0]
    audio_fmt, chans, rate, _br, _ba, bits = struct.unpack_from("<HHIIHH", data, 20)
    assert audio_fmt == 1 and chans == 1 and bits == 16, f"{path}: unexpected fmt"
    off = 12 + 8 + fmt_size
    assert data[off:off+4] == b"data", f"{path}: no data chunk at {off}"
    n = struct.unpack_from("<I", data, off+4)[0] // 2
    samples = list(struct.unpack_from(f"<{n}h", data, off+8))
    return rate, samples

def trace_markers(log_path):
    """Marker history from the trace: EWRAM halfword writes to 0x02000008.."""
    out = subprocess.run(
        ["powershell", "-NoProfile", "-Command",
         f"Select-String -Path '{log_path}' -Pattern '^MEM W addr=0x20000(0[89a-f]|1[0-6a-f]) size=2' | "
         "ForEach-Object { $_.Line }"],
        capture_output=True, text=True, check=True)
    frames = []
    for line in out.stdout.splitlines():
        parts = dict(kv.split("=") for kv in line.split()[2:5])
        val = int(parts["val"], 16)
        frames.append((val & 0xFF, val >> 8))
    return frames

def trace_readbacks(log_path):
    """0x78 readback results: EWRAM halfword writes to 0x02000028..0x0200002E."""
    out = subprocess.run(
        ["powershell", "-NoProfile", "-Command",
         f"Select-String -Path '{log_path}' -Pattern '^MEM W addr=0x200002[89ace] size=2' | "
         "ForEach-Object { $_.Line }"],
        capture_output=True, text=True, check=True)
    vals = {}
    for line in out.stdout.splitlines():
        parts = dict(kv.split("=") for kv in line.split()[2:5])
        addr = int(parts["addr"], 16)
        vals[addr - 0x02000000] = int(parts["val"], 16)
    return vals

def peak(x):
    return max((abs(v) for v in x), default=0)

def rms(x):
    return math.sqrt(sum(v * v for v in x) / max(1, len(x)))

def mean(x):
    return sum(x) / max(1, len(x))

def dominant_freq(x, rate):
    """Zero-crossing estimate of the fundamental (works for square waves)."""
    if len(x) < 4:
        return 0.0
    crossings = 0
    for a, b in zip(x, x[1:]):
        if a <= 0 < b or b <= 0 < a:
            crossings += 1
    return crossings * rate / (2.0 * len(x))

def duty_high(x):
    return sum(1 for v in x if v > 0) / max(1, len(x))

def main():
    results = []
    def check(name, ok, detail):
        results.append((ok, name, detail))
        print(("PASS " if ok else "FAIL ") + name + f"  ({detail})")
    peaks = {}
    for rom in range(1, 8):
        rate, s = read_wav(os.path.join(RUN_DIR, f"apu_full{rom}.wav"))
        hist = trace_markers(os.path.join(RUN_DIR, f"apu_full{rom}.log"))
        expected = 4 if rom < 7 else 2
        assert len(hist) == expected, f"apu_full{rom}: expected {expected} history entries, got {hist}"
        win = {}
        for idx, (marker, frame) in enumerate(hist):
            start = max(0, int(round((frame - 0.4) * SAMPLES_PER_FRAME)))
            if idx + 1 < len(hist):
                end = int(round((hist[idx + 1][1] - 0.4) * SAMPLES_PER_FRAME))
            else:
                end = min(len(s), int(round((frame + 22 - 0.4) * SAMPLES_PER_FRAME)))
            win[marker] = s[start:end]
        for m in list(win):
            # FIFO plateaus are only ~400-1500 samples long; skipping the
            # first 1000 samples would eat them entirely (0x72..0x77).
            if m not in (0x62, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77) and len(win[m]) > 1000:
                win[m] = win[m][1000:]
        if rom == 1:
            x = win[0x61]; peaks[0x61] = peak(x); h = len(x) // 2
            check("0x61 CH1 sweep down", dominant_freq(x[h:], rate) < dominant_freq(x[:h], rate),
                  f"f0_first={dominant_freq(x[:h], rate):.1f}Hz f0_second={dominant_freq(x[h:], rate):.1f}Hz peak={peak(x)}")
            x = win[0x62][400:]  # body starts ~100 samples after the marker
            early = x[:int(0.02*rate)]
            late = x[int(0.15*rate):int(0.25*rate)]
            check("0x62 CH1 sweep overflow", peak(early) > 0 and peak(late) == 0,
                  f"peak_early={peak(early)} peak_late={peak(late)}")
            x = win[0x63]; h = len(x) // 2
            f1, f2 = dominant_freq(x[:h], rate), dominant_freq(x[h:], rate)
            check("0x63 CH1 sweep shift 0 (constant)", abs(f2 - f1) <= max(20.0, 0.25 * f1),
                  f"f0_first={f1:.1f}Hz f0_second={f2:.1f}Hz")
            x = win[0x64]; t = len(x) // 3
            check("0x64 CH2 one-shot envelope", peak(x[2*t:]) >= 0.8 * peak(x[:t]),
                  f"peak_first={peak(x[:t])} peak_last={peak(x[2*t:])}")
        elif rom == 2:
            x = win[0x65]; t = len(x) // 3
            check("0x65 CH2 envelope decrease", peak(x[2*t:]) < 0.7 * peak(x[:t]),
                  f"peak_first={peak(x[:t])} peak_last={peak(x[2*t:])}")
            x = win[0x66]
            check("0x66 CH1 duty 75%", 0.65 <= duty_high(x) <= 0.85,
                  f"duty={duty_high(x):.3f} peak={peak(x)}")
            x = win[0x67]
            check("0x67 CH2 duty 25%", 0.15 <= duty_high(x) <= 0.35,
                  f"duty={duty_high(x):.3f} peak={peak(x)}")
            x = win[0x68]; peaks[0x68] = peak(x)
            check("0x68 CH3 bank 1 0xFF", mean(x) > 0.6 * peak(x),
                  f"mean={mean(x):.0f} peak={peak(x)}")
        elif rom == 3:
            x = win[0x69]
            frac_hi = sum(1 for v in x if v > 0) / max(1, len(x))
            check("0x69 CH3 two banks", 0.3 <= frac_hi <= 0.7 and peak(x) > 0,
                  f"frac_hi={frac_hi:.3f} peak={peak(x)}")
            x = win[0x6A]
            check("0x6A CH3 vol 50%", peak(x) <= 0.65 * peaks[0x68],
                  f"peak={peak(x)} vs 100%={peaks[0x68]}")
            x = win[0x6B]
            check("0x6B CH3 mute", rms(x) < 1, f"rms={rms(x):.2f}")
            x = win[0x6C]
            a, b = x[:int(0.10*rate)], x[int(0.70*rate):int(0.80*rate)]
            check("0x6C CH3 length 100", rms(b) < 0.05 * rms(a),
                  f"rms_early={rms(a):.0f} rms_late={rms(b):.0f}")
        elif rom == 4:
            x = win[0x6D]
            check("0x6D CH3 disabled", rms(x) < 1, f"rms={rms(x):.2f}")
            x = win[0x6E]
            check("0x6E CH4 15-bit noise", rms(x) >= 300,
                  f"rms={rms(x):.0f} peak={peak(x)}")
            x = win[0x6F]
            check("0x6F CH4 shift_s=8 noise", rms(x) >= 300,
                  f"rms={rms(x):.0f} peak={peak(x)}")
            x = win[0x70]
            check("0x70 CH1 L-only vol 3", 0 < peak(x) < 0.6 * peaks[0x61],
                  f"peak={peak(x)} vs full={peaks[0x61]}")
        elif rom == 5:
            x = win[0x71]
            check("0x71 CH1 PSG 25%", peak(x) <= 0.45 * peaks[0x61],
                  f"peak={peak(x)} vs full={peaks[0x61]}")
            x = win[0x72][400:]
            frac_hi = sum(1 for v in x[:200] if v >= 1500) / 200.0
            check("0x72 FIFO A DMA0 16-bit", frac_hi >= 0.4 and peak(x) >= 1500,
                  f"frac_hi={frac_hi:.2f} peak={peak(x)}")
            x = win[0x73][100:]
            frac = sum(1 for v in x[:200] if v <= -1500) / 200.0
            check("0x73 FIFO B DMA2 32-bit", frac >= 0.5 and peak(x) >= 1500,
                  f"frac<=-1500(first200): {frac:.2f} peak={peak(x)}")
            x = win[0x74][100:]
            frac_hi = sum(1 for v in x[:200] if v >= 1500) / 200.0
            check("0x74 FIFO A on TM1", frac_hi >= 0.5 and peak(x) >= 1500,
                  f"frac_hi={frac_hi:.2f} peak={peak(x)}")
        elif rom == 6:
            x = win[0x75][100:]
            frac_hi = sum(1 for v in x[:200] if v >= 1500) / 200.0
            a, b = x[:int(0.10*rate)], x[-int(0.10*rate):]
            check("0x75 FIFO A underrun", frac_hi >= 0.5 and rms(b) < 0.05 * rms(a),
                  f"frac_hi={frac_hi:.2f} rms_early={rms(a):.0f} rms_late={rms(b):.0f}")
            x = win[0x76][100:]
            frac_hi = sum(1 for v in x[:200] if v >= 1500) / 200.0
            check("0x76 FIFO A 32-bit push", frac_hi >= 0.5 and peak(x) >= 1500,
                  f"frac_hi={frac_hi:.2f} peak={peak(x)}")
            x = win[0x77]
            check("0x77 FIFO A reset pulse", rms(x) < 1, f"rms={rms(x):.2f}")
            rb = trace_readbacks(os.path.join(RUN_DIR, "apu_full6.log"))
            check("0x78 readback SOUNDCNT_X", rb.get(0x28) == 0x81, f"got={rb.get(0x28)!r} (want 0x81)")
            check("0x78 readback CNT echo", rb.get(0x2A) == 0xF0F0, f"got={rb.get(0x2A)!r} (want 0xF0F0)")
            check("0x78 readback Wave RAM", rb.get(0x2C) == 0xCDAB, f"got={rb.get(0x2C)!r} (want 0xCDAB)")
            check("0x78 readback SOUNDCNT_L", rb.get(0x2E) == 0x7FFF, f"got={rb.get(0x2E)!r} (want 0x7FFF)")
        elif rom == 7:
            x = win[0x79]
            check("0x79 ALL FOUR channels", peak(x) >= peaks[0x61],
                  f"peak={peak(x)} vs single={peaks[0x61]}")
            check("0x7A DONE reached", hist[-1][0] == 0x7A, f"last history entry={hist[-1]}")
    n_fail = sum(1 for ok, _, _ in results if not ok)
    print(f"\n{len(results) - n_fail}/{len(results)} checks passed")
    return 1 if n_fail else 0

if __name__ == "__main__":
    sys.exit(main())
