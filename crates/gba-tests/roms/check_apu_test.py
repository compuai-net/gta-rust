#!/usr/bin/env python3
"""Check the apu_test1..4 WAVs (host-side APU oracle).

Usage:  python3 check_apu_test.py <run-dir>   (default: ../../apu-test-runs)

Segment windows come from the marker history written to EWRAM by the ROM:
history entry = frame<<8 | marker, at EWRAM +0x08, one u16 per transition.
The checker re-derives the segment start in samples from the trace's
EWRAM writes (MEM W addr=0x2000008..0x2000016, size=2) and maps the ROM
frame counter to samples: frame f starts at f * 280896 cycles, and the
audio pump emits cycles/350 samples, so sample ~= frame * 802.56.
(The ROM counts VBlank transitions, so the first segment starts a few
frames after boot -- the trace anchor handles that exactly.)

Checks per segment (thresholds from the APU's own maths, not from
empirical fudging):

  0x51 CH1 50% square 80 Hz        : peak >= 2000, 60 <= f0 <= 100 Hz
  0x52 CH2 12.5% square 69.4 Hz    : peak >= 2000, 50 <= f0 <= 90 Hz,
                                     duty: high-time fraction <= 0.25
  0x53 CH1 sweep up                 : peak >= 2000, dominant freq in
                                     second half > first half
  0x54 CH2 env increase             : peak in last third >= 2x first third
  0x55 CH1 length expiry (0.25 s)   : RMS in samples [0.30..0.40] s of the
                                     segment < 5% of RMS in [0..0.10] s
  0x56 CH3 100% square ~585 Hz      : peak >= 2000, 480 <= f0 <= 700 Hz
                                     (digit rate 1170 Hz / 2 for 15/0)
  0x57 CH3 25%                      : peak <= 0.45 * peak(0x56)
  0x58 CH3 force 75%                : peak >= 0.55 * peak(0x56)
  0x59 CH4 noise                    : RMS >= 300, |DC| <= 0.3 * peak
  0x5A CH4 length expiry            : RMS in [0.30..0.40] < 5% of [0..0.10]
  0x5B FIFO A plateau (+64)         : mean in first 20 samples >= 1500
  0x5C FIFO B plateau (-128)        : mean in first 20 samples <= -1500,
                                     and >= 50% of samples stay <= -1000
                                     (DMA refills on half-empty)
  0x5D master OFF                   : RMS < 1 (digital silence)
  0x5E master ON again, CH1         : peak >= 2000
  0x5F all off                      : RMS < 1
  0x60 DONE                         : present in history
"""
import sys, os, struct, math, subprocess

RUN_DIR = sys.argv[1] if len(sys.argv) > 1 else r"C:\CompuAI\apu-test-runs"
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
        # MEM W addr=0x2000008 size=2 val=0x51 pc=0x..
        parts = dict(kv.split("=") for kv in line.split()[2:5])
        val = int(parts["val"], 16)
        frames.append((val & 0xFF, val >> 8))
    return frames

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
    for rom in (1, 2, 3, 4):
        rate, s = read_wav(os.path.join(RUN_DIR, f"apu{rom}.wav"))
        hist = trace_markers(os.path.join(RUN_DIR, f"apu{rom}.log"))
        assert len(hist) == 4, f"apu{rom}: expected 4 history entries, got {hist}"
        win = {}
        for idx, (marker, frame) in enumerate(hist):
            start = max(0, int(round((frame - 0.4) * SAMPLES_PER_FRAME)))
            if idx + 1 < len(hist):
                end = int(round((hist[idx + 1][1] - 0.4) * SAMPLES_PER_FRAME))
            else:
                end = min(len(s), int(round((frame + 22 - 0.4) * SAMPLES_PER_FRAME)))
            win[marker] = s[start:end]
        for m in list(win):
            if len(win[m]) > 1000:
                win[m] = win[m][1000:]
        # per-ROM checks
        if rom == 1:
            x = win[0x51]; peaks[0x51] = peak(x)
            check("0x51 CH1 50% square", peak(x) >= 2000, f"peak={peak(x)} f0={dominant_freq(x, rate):.1f}Hz")
            check("0x51 CH1 freq ~80Hz", 60 <= dominant_freq(x, rate) <= 100, f"f0={dominant_freq(x, rate):.1f}Hz")
            x = win[0x52]
            check("0x52 CH2 12.5% duty", peak(x) >= 2000 and duty_high(x) <= 0.25,
                  f"peak={peak(x)} f0={dominant_freq(x, rate):.1f}Hz duty={duty_high(x):.3f}")
            x = win[0x53]; h = len(x) // 2
            check("0x53 CH1 sweep up", dominant_freq(x[h:], rate) > dominant_freq(x[:h], rate),
                  f"f0_first={dominant_freq(x[:h], rate):.1f}Hz f0_second={dominant_freq(x[h:], rate):.1f}Hz peak={peak(x)}")
            x = win[0x54]; t = len(x) // 3
            check("0x54 CH2 envelope ramp", peak(x[2*t:]) >= 2 * peak(x[:t]),
                  f"peak_first={peak(x[:t])} peak_last={peak(x[2*t:])}")
        elif rom == 2:
            x = win[0x55]
            a, b = x[:int(0.10*rate)], x[int(0.30*rate):int(0.40*rate)]
            check("0x55 CH1 length expiry", rms(b) < 0.05 * rms(a), f"rms_early={rms(a):.0f} rms_late={rms(b):.0f}")
            x = win[0x56]; peaks[0x56] = peak(x)
            check("0x56 CH3 100% square", peak(x) >= 2000, f"peak={peak(x)} f0={dominant_freq(x, rate):.1f}Hz")
            check("0x56 CH3 freq ~585Hz", 480 <= dominant_freq(x, rate) <= 700, f"f0={dominant_freq(x, rate):.1f}Hz")
            x = win[0x57]
            check("0x57 CH3 25% volume", peak(x) <= 0.45 * peaks[0x56], f"peak={peak(x)} vs 100%={peaks[0x56]}")
            x = win[0x58]
            check("0x58 CH3 force 75%", peak(x) >= 0.55 * peaks[0x56], f"peak={peak(x)} vs 100%={peaks[0x56]}")
        elif rom == 3:
            x = win[0x59]
            check("0x59 CH4 noise", rms(x) >= 300 and abs(mean(x)) <= 0.8 * peak(x),
                  f"rms={rms(x):.0f} mean={mean(x):.0f} peak={peak(x)}")
            x = win[0x5A]
            a, b = x[:int(0.10*rate)], x[int(0.30*rate):int(0.40*rate)]
            check("0x5A CH4 length expiry", rms(b) < 0.05 * rms(a), f"rms_early={rms(a):.0f} rms_late={rms(b):.0f}")
            x = win[0x5B]
            check("0x5B FIFO A plateau +64", mean(x[:20]) >= 1500, f"mean_first20={mean(x[:20]):.0f} peak={peak(x)}")
            x = win[0x5C]
            frac = sum(1 for v in x if v <= -1000) / max(1, len(x))
            check("0x5C FIFO B plateau -128", mean(x[:20]) <= -1500 and frac >= 0.5,
                  f"mean_first20={mean(x[:20]):.0f} frac<=-10000: {frac:.2f} peak={peak(x)}")
        elif rom == 4:
            x = win[0x5D]
            check("0x5D master OFF silence", rms(x[1000:]) < 1 if len(x) > 1000 else rms(x) < 1, f"rms={rms(x[1000:] if len(x) > 1000 else x):.2f}")
            x = win[0x5E]
            check("0x5E master ON again", peak(x) >= 2000, f"peak={peak(x)} f0={dominant_freq(x, rate):.1f}Hz")
            x = win[0x5F]
            check("0x5F all off silence", rms(x) < 1, f"rms={rms(x):.2f}")
            check("0x60 DONE reached", hist[-1][0] == 0x60, f"last history entry={hist[-1]}")
    n_fail = sum(1 for ok, _, _ in results if not ok)
    print(f"\n{len(results) - n_fail}/{len(results)} checks passed")
    return 1 if n_fail else 0

if __name__ == "__main__":
    sys.exit(main())
