#!/usr/bin/env python3
"""Crash-Audio spectrum: look for the 16-sample loop line (21 kHz / 16 =
1312.5 Hz) and general content stats. Usage: analyze_wav.py <file.wav>"""
import struct, sys, math

def load(path):
    d = open(path, "rb").read()
    assert d[:4] == b"RIFF" and d[8:12] == b"WAVE", "not a WAV"
    pos, fmt, data = 12, None, None
    while pos + 8 <= len(d):
        cid, ln = d[pos:pos+4], struct.unpack_from("<I", d, pos+4)[0]
        if cid == b"fmt ": fmt = d[pos+8:pos+8+ln]
        elif cid == b"data": data = d[pos+8:pos+8+ln]
        pos += 8 + ln + (ln & 1)
    # fmt: audio_format(2) channels(2) sample_rate(4) ...
    channels = struct.unpack_from("<H", fmt, 2)[0]
    rate = struct.unpack_from("<I", fmt, 4)[0]
    bits = struct.unpack_from("<H", fmt, 14)[0]
    assert channels == 1 and bits == 16, (channels, bits)
    return rate, struct.unpack("<{n}h".format(n=len(data)//2), data)

def top_bins(samples, rate, n_bins=16):
    # Hann-windowed DFT on the middle 1 s (or all if shorter).
    half = len(samples)//2
    seg = samples[half - rate: half] if len(samples) >= 2*rate else list(samples)
    seg = [s * (0.5 - 0.5*math.cos(2*math.pi*i/(len(seg)-1))) for i, s in enumerate(seg)]
    freqs = []
    for k in range(1, min(8000, rate//2)):
        re = sum(x*math.cos(2*math.pi*k*i/len(seg)) for i, x in enumerate(seg))
        im = sum(x*math.sin(2*math.pi*k*i/len(seg)) for i, x in enumerate(seg))
        freqs.append((math.hypot(re, im), k*rate/len(seg)))
    freqs.sort(reverse=True)
    return freqs[:n_bins]

rate, s = load(sys.argv[1])
nz = sum(1 for x in s if x != 0)
mean = sum(s)/len(s)
rms = math.sqrt(sum(x*x for x in s)/len(s))
print(f"file: {sys.argv[1]}")
print(f"rate={rate} samples={len(s)} ({len(s)/rate:.1f}s) non-zero={nz} ({100*nz/len(s):.1f}%)")
print(f"min={min(s)} max={max(s)} mean={mean:.1f} rms={rms:.1f}")
# 16-sample periodicity: mean absolute difference between sample and sample+16
d16 = sum(abs(s[i]-s[i+16]) for i in range(len(s)-16))/(len(s)-16)
d15 = sum(abs(s[i]-s[i+15]) for i in range(len(s)-15))/(len(s)-15)
d32 = sum(abs(s[i]-s[i+32]) for i in range(len(s)-32))/(len(s)-32)
print(f"period-16 mean|diff|={d16:.1f} period-15={d15:.1f} period-32={d32:.1f}")
print("top spectral lines (middle 1 s):")
for mag, f in top_bins(s, rate):
    print(f"  {f:8.1f} Hz  mag {mag:.3e}")
