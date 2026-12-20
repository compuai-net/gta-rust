#!/usr/bin/env python3
"""Run all apu_full1..7 ROMs with gba_cli and write WAV+trace to a run dir.

Usage:  python3 run_apu_full.py [run-dir] [frames]
Default run-dir: C:\\CompuAI\\apu-full-runs ; frames: 95.
Requires target/release/gba_cli.exe (cargo build --release -p gba-cli).
"""
import subprocess, os, sys

HERE = os.path.dirname(os.path.abspath(__file__))
CLI = os.path.join(HERE, "..", "..", "..", "target", "release", "gba-cli.exe")
RUN_DIR = sys.argv[1] if len(sys.argv) > 1 else r"C:\CompuAI\apu-full-runs"
FRAMES = sys.argv[2] if len(sys.argv) > 2 else "95"

def main():
    assert os.path.exists(CLI), f"gba_cli not built: {CLI} (cargo build --release -p gba-cli)"
    os.makedirs(RUN_DIR, exist_ok=True)
    for i in range(1, 8):
        rom = os.path.join(HERE, "..", "data", f"apu_full{i}.gba")
        wav = os.path.join(RUN_DIR, f"apu_full{i}.wav")
        log = os.path.join(RUN_DIR, f"apu_full{i}.log")
        print(f"running apu_full{i} ...", flush=True)
        r = subprocess.run([CLI, "--rom", rom, "--frames", FRAMES,
                            "--wav", wav, "--trace", log],
                           capture_output=True, text=True)
        print(f"  exit={r.returncode} wav={os.path.getsize(wav) if os.path.exists(wav) else 'MISSING'}")
        if r.returncode != 0:
            print("  stdout:", r.stdout[-500:])
            print("  stderr:", r.stderr[-500:])

if __name__ == "__main__":
    main()

