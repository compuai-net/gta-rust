# gta-rust

Rust-Konvertierung des [CompuAI GBA-Emulators](https://github.com/compuai-net/gba-emulator)
(C++20, ~19.900 Zeilen src/, davon ~15.100 im Kern).

Dieses Repo startet mit der **Evaluierung + dem Migrationsplan** (siehe
[`MIGRATION.md`](MIGRATION.md)). Quellmaterial, Goldens und Tests bleiben im
`gba-emulator`-Repo; `gta-rust` wird den Kern schrittweise, golden-verifiziert,
neu in Rust implementieren.

## Status
- [x] Evaluierung / Migrationsplan (Phase 0)
- [x] Phase 1: Toolchain + Workspace-Skelett
- [x] Phase 2: APU-Pilot (23/23 WAV-Golden-Parität)
- [x] Phase 3: CPU/MMU/Timing (ARM+THUMB, Bus/MMIO, Trace-Vertrag byte-identisch)
- [x] Phase 4: PPU (Modi 0–5) + DMA/Bus/Timer (7/7 Golden-Renders pixelgenau)
- [x] Phase 5: Cart-Medien + Savestates (96/96 Cart, Blob SHA256-identisch)
- [x] Phase 6a: CLI + native Rust-API (82/82 Suite, CLI-Goldens byte-/pixel-identisch)
- [x] Phase 6b: GUI (handgeschriebene SDL2-FFI, headless-Parität AE=0, Zyklus-Parität byte-identisch zur C++-GUI)
- [x] Phase 7: parity-complete (11/11 ROMs: Zyklen+PNG+WAV-Bytes; 8 Trace-Logs byte-identisch) + Release (musl-static Tarball, Perf 16–23 % schneller als C++ -O3)

## gba-gui — Build & Start

**[→ docs/GUI-ANLEITUNG.md](docs/GUI-ANLEITUNG.md)** — eindeutige Schritt-für-Schritt-Anleitung
(inkl. Pflicht-Check für den DMA-Runaway-Guard `605cb79` und `--release`-Pflicht).
Kurzform:

```sh
git pull origin main
git log -1 --oneline     # muss 605cb79 (oder neuer) sein
cargo build --release -p gba-gui
./target/release/gba-gui DeinRom.gba --bios crates/gba-tests/bios/emibios_gba_bios.bin
```

## `gba-cli` — Headless-Treiber (Phase 6a)

Rust-Rewrite des C++-`gba_cli`; Argumente, Exit-Codes und Ausgabeformate sind
1:1 kompatibel (Tooling wie `scripts/run-tests.sh` funktioniert unverändert):

```sh
cargo build -p gba-cli
target/debug/gba-cli --rom tests/roms/scroll.gba --frames 10 \
    --png out.png --wav out.wav --trace out.log --bench
```

Opt-in-Details in [`MIGRATION.md`](MIGRATION.md) (Phase 6) und
`crates/gba-cli/tests/cli_parity.rs` (Golden-Gate: Zyklus-Total, PNG-Pixel,
WAV-Bytes, Trace-Bytes gegen die C++-Referenz).

Siehe `MIGRATION.md` für Details, Risikobewertung und Aufwands-Schätzung.

## Logging (Debugging)

Crate `gta-log` (Workspace-Mitglied) liefert level-basiertes Logging für den Kern:

```rust
use gta_log::{gdebug, gtrace, init_from_env};
init_from_env();               // liest GTA_LOG / GTA_LOG_MODULE / GTA_LOG_FILE
gtrace!("apu mmio write a=0x{:08X}", a);
```

- Level: `off | error | warn | info | debug | trace` (Default `info`),
  Makros `gerror!/gwarn!/ginfo!/gdebug!/gtrace!` — disabled Logs kosten nur
  einen Atomic-Load (heutil-sicher, auch in PPU/CPU-Hot-Pfaden).
- `GTA_LOG_MODULE=apu` filtert auf Modul-Pfade (Substring).
- `GTA_LOG_FILE=/tmp/gta.log` schreibt in eine Datei (sonst stderr).
- `set_cycle_source(|| cpu.cycles())` präft die Zeile mit dem Zyklus-Zähler,
  z. B. `[DEBUG c=168736375] apu: ...` (Anbindung folgt mit Phase 3/cpu).
- Demo: `GTA_LOG=trace cargo run -p gta-log --example demo`
