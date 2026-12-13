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
