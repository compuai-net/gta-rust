#!/bin/bash
# Headless GUI verification (Rust gba-gui vs C++ reference & CLI goldens).
# Requires: SDL_VIDEODRIVER=dummy, the Rust build, and the C++ reference
# binaries in /workspace/gba-emulator/build-gui (optional -- cycle-parity
# check is skipped when absent).
set -u
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
GUI="$ROOT/target/debug/gba-gui"
CLI="$ROOT/target/debug/gba-cli"
ROMS=/workspace/gba-emulator/tests/roms
CPP_GUI=/workspace/gba-emulator/build-gui/gba_gui
TMP="$(mktemp -d /workspace/.tmp/guiv-XXXXXX)"
export SDL_VIDEODRIVER=dummy
fail=0
[ -x "$GUI" ] || { echo "gui-verify: build gba-gui first"; exit 2; }

# 1. GUI==CLI pixel parity (scroll.gba, 120 frames) -- AE must be 0.
"$GUI" "$ROMS/scroll.gba" --frames 120 --screenshot "$TMP/gui.ppm" >/dev/null 2>&1
"$CLI" --rom "$ROMS/scroll.gba" --frames 120 --png "$TMP/cli.png" >/dev/null 2>&1
magick "$TMP/gui.ppm" "$TMP/gui.png" 2>/dev/null
ae=$(compare -metric AE "$TMP/gui.png" "$TMP/cli.png" null: 2>&1 | sed 's/ .*//')
if [ "$ae" = "0" ]; then echo "gui-verify: GUI==CLI pixel parity AE=0 OK"; else echo "gui-verify: pixel parity FAIL AE=$ae"; fail=1; fi

# 2. Key paths: --press A and the FFI event seam --inject-key 29 (Z=A)
#    must both turn the keys.gba screen red (srgb(255,0,0)) and match.
"$GUI" "$ROMS/keys.gba" --frames 60 --press A --screenshot "$TMP/press.ppm" >/dev/null 2>&1
"$GUI" "$ROMS/keys.gba" --frames 60 --inject-key 29 --screenshot "$TMP/inject.ppm" >/dev/null 2>&1
magick "$TMP/press.ppm" "$TMP/press.png" 2>/dev/null
magick "$TMP/inject.ppm" "$TMP/inject.png" 2>/dev/null
px=$(magick "$TMP/press.png" -format '%[pixel:p{120,80}]' info: 2>/dev/null)
if [ "$px" = "srgb(255,0,0)" ]; then echo "gui-verify: --press A -> red OK"; else echo "gui-verify: --press FAIL $px"; fail=1; fi
ae=$(compare -metric AE "$TMP/press.png" "$TMP/inject.png" null: 2>&1 | sed 's/ .*//')
if [ "$ae" = "0" ]; then echo "gui-verify: FFI event seam identical OK"; else echo "gui-verify: seam FAIL AE=$ae"; fail=1; fi

# 3. Cycle parity vs the C++ GUI (same ROM, same frame count).
if [ -x "$CPP_GUI" ]; then
  c1=$("$CPP_GUI" "$ROMS/scroll.gba" --frames 600 2>/dev/null | tail -1 | grep -o 'cycles=[0-9]*')
  c2=$("$GUI" "$ROMS/scroll.gba" --frames 600 2>/dev/null | tail -1 | grep -o 'cycles=[0-9]*')
  if [ -n "$c1" ] && [ "$c1" = "$c2" ]; then echo "gui-verify: cycle parity vs C++ GUI OK ($c2)"; else echo "gui-verify: cycle parity FAIL cpp=$c1 rust=$c2"; fail=1; fi
fi

# 4. F4 savestate round-trip hotkey through the injected event queue.
cp "$ROMS/scroll.gba" "$TMP/rt.gba"
out=$("$GUI" "$TMP/rt.gba" --frames 30 --inject-key 61 --state "$TMP/rt.gstate" 2>&1)
if echo "$out" | grep -q "state round-trip OK"; then echo "gui-verify: F4 round-trip OK"; else echo "gui-verify: F4 FAIL"; fail=1; fi

rm -rf "$TMP"
[ "$fail" = "0" ] && echo "gui-verify: ALL OK" || { echo "gui-verify: FAILURES"; exit 1; }
