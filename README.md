# gta-rust

Rust-Konvertierung des [CompuAI GBA-Emulators](https://github.com/compuai-net/gba-emulator)
(C++20, ~19.900 Zeilen src/, davon ~15.100 im Kern).

Dieses Repo startet mit der **Evaluierung + dem Migrationsplan** (siehe
[`MIGRATION.md`](MIGRATION.md)). Quellmaterial, Goldens und Tests bleiben im
`gba-emulator`-Repo; `gta-rust` wird den Kern schrittweise, golden-verifiziert,
neu in Rust implementieren.

## Status
- [x] Evaluierung / Migrationsplan (Phase 0)
- [ ] Phase 1: Toolchain + Skelett + FFI-Referenzorakel
- [ ] Phase 2: APU-Pilot (erstes Modul, WAV-Golden-Verifikation)
- [ ] Phase 3: CPU/MMU/Timing (schwerste Stufe)
- [ ] Phase 4: PPU (Modi 0–5) + DMA/Bus
- [ ] Phase 5: Timer, Cart-Medien, Savestates
- [ ] Phase 6: CLI/GUI/API-Frontends (rust-idiomatisch)
- [ ] Phase 7: parity-complete + Release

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
