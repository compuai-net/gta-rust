# Overall test coverage — gta-rust

Stand: 2026-12-13 · Suite: **96/96 grün** (92 bestehend + 4 Meta-Tests aus
`coverage_inventory.rs`, die diese Matrix maschinell festnageln).
Referenz: C++ `gba-emulator` (pixel-/byte-/zyklus-parität) + echtes emibios
(`assets/gba_bios.bin`, md5-geprüft) als unabhängige Gegenprobe.

## 1. Test-Inventar (pro Crate/Datei)

| Crate / Datei | Tests | Prüft |
|---|---|---|
| `gba-core/src/cpu.rs` (Unit) | 6 | Bank-Index, Barrel-Shift-Carry, Cond-Codes, ALU-Basics, C-Long-Parser, Reset-Seeds |
| `gba-core/tests/apu_parity.rs` | 23 | PSG Kanal 1–4 (Duty/Sweep/Ton/Hüllform/Länge), FIFO A/B (Mix, Byte-Order, Gating, Overflow, Push-Level), Master-Off-Reset, SOUNDCNT_H-FIFO-Puls, timer-getriebener Verbrauch |
| `gba-cli/tests/cli_parity.rs` | 7 | PNG/WAV/Zyklus-Parität über **alle** ROMs, Savestate-CLI-Roundtrip, Trace-Dump, Fehlerpfade, --help, Bench-Zeile |
| `gta-log/tests/logging.rs` | 2 | Logging-Kontrakt |
| `gba-tests/tests/bus_mmio.rs` | 15 | MMIO-Registry (97 Register, 1:1 C++ `mmio_table.inc`), Reset-Werte, Zugriffsemanik (Ro/Wo/Rw), BIOS-Shim-Region + Wort-Parität, IWRAM-Mirror, EWRAM/Palette/VRAM/OAM, ROM-Region+Mirroring, Open-Bus/Cart-Stubs, HALT-Latch + Keys, Sound-Window-Routing, Loop-Trace |
| `gba-tests/tests/golden_render.rs` | 7 | Pixel-exakte Frame-Parität: mode3 (384 B/Zeile), mode4 (240 B/Zeile, 2 Frames), scroll (HOF/VOF), winfx (Fenster+Farbeffekte), affine (BG2-Matrizen), timerscroll (timer-getrieben), dma3stream (DMA3-FIFO) |
| `gba-tests/tests/machine_boot.rs` | 6 | Boot-Handoff == C++, Boot-Fehlermeldung, run_to_cycle-Guard ohne Boot, 10-Frames-Zyklus-Parität, run_frame, Heartbeat-Format |
| `gba-tests/tests/cart_save.rs` | 1 | EEPROM/SRAM/Flash (inkl. CFI-Unlock, Bank-Wechsel), DMA3-Streams, Save-Datei — gegen C++ `gba_cart_tests` |
| `gba-tests/tests/cart_persistence.rs` | 1 | Cart-Rom-Persistenz green/blue |
| `gba-tests/tests/savestate_rt.rs` | 1 | Roundtrip (Framebuffer-Diff = 0) |
| `gba-tests/tests/savestate_blob_parity.rs` | 1 | Blob **byte-identisch** zum C++-Savestate (565 993 B, SHA256) |
| `gba-tests/tests/trace_contract.rs` | 4 | Instr-Präfix == Golden, MEM/MMIO-Trace == Golden, Kind-Klassifikationsgrenzen, Trace sieht Reads+Writes mit PC |
| `gba-tests/tests/swi_div_cpu.rs` | 1 | SWI #6 Div: 21 Cases (Trunkierung, Rest-Vorzeichen, b=0, i32::MIN/-1-Wrap, MAX32/-1-Falle) |
| `gba-tests/tests/swi_rom_vectors.rs` | 2 | **346 ROM-Vektoren** (zur Laufzeit aus SWITESTS extrahiert) gegen `svc_div`; Completeness-Guard |
| `gba-tests/tests/swi_suite.rs` | 1 | End-to-End: `divcheck` ARM + THUMB booten und stimmen überein |
| `gba-tests/tests/thumb_imm_offsets.rs` | 6 | THUMB LDR/STR imm5 breitenabhängig (Word ×4 / Byte ×1 / Half ×2) — Regression des emibios-Boot-Fixes |
| `gba-tests/tests/cpu_arm.rs` / `cpu_thumb.rs` | 1+1 | ARM-/THUMB-Instruktions-Trace == C++-Golden |
| `gba-tests/tests/audio_ring.rs` | 5 | Audio-Ring (Kapazität, FIFO-Reihenfolge, Overrun-Drop, 2 s Default) |
| `gba-tests/tests/golden_smoke.rs` | 1 | Workspace-Build-Smoke |
| `gba-tests/tests/coverage_inventory.rs` | 4 | **Meta:** MMIO-Geräte-Fläche (97), ROM-Inventar (16), Test-Kategorie-Inventar (21 Dateien), SWI-Fläche (#6) |

## 2. Abdeckungs-Matrix (Hardware-Komponente → Status)

| Komponente | Core-Modul | Abgedeckt durch | Status |
|---|---|---|---|
| CPU ARM-Interpreter | `cpu.rs` | cpu_arm-Golden, cpu-Unit (6), golden_render, machine_boot | ✅ |
| CPU THUMB | `cpu.rs` | cpu_thumb-Golden, thumb_imm_offsets (6), swi_suite THUMB | ✅ |
| Bus / MMIO-Registry | `bus.rs`, `mmio.rs` | bus_mmio (15), cpp_table_parity (97 Register) | ✅ |
| BIOS-Shim (Vector-Tabelle) | `bus.rs` | bios_shim_region, bios_shim_words_parity | ✅ |
| PPU Mode 0/1 (Text-BG) | `ppu.rs` | scroll-HOF/VOF-Golden | ✅ |
| PPU Mode 3/4 (Bitmap) | `ppu.rs` | mode3-, mode4-Golden (pixel-exakt) | ✅ |
| PPU Mode 5 | `ppu.rs` | implementiert, **kein Golden-ROM** | ⚠️ teilweise |
| PPU Affine (BG2/3) | `ppu.rs` | affine-Golden (Matrizen) | ✅ |
| Fenster / Blend / Mosaic | `ppu.rs` | winfx-Golden | ✅ |
| Timer 0–3 | `timers.rs` | timerscroll-Golden, TM-Register (bus_mmio), apu timer_driven | ✅ |
| DMA 0–3 (FIFO-Stream) | `dma.rs`, `bus.rs` | dma3stream-Golden, cart_save DMA3, MMIO-Register | ✅ |
| APU (PSG 4 Kan + FIFO) | `apu.rs` | apu_parity (23), audio_ring (5), sound_window_routing | ✅ |
| Cart: EEPROM/SRAM/Flash | `cart_save.rs` | cart_save (Media-Parität C++), cart_*.gba, cart_persistence | ✅ |
| Savestate | `savestate.rs` | savestate_rt, Blob-Parität byte-identisch | ✅ |
| Boot-Handoff / Zyklus-Parität | `machine.rs`, `driver.rs` | machine_boot (6), cli png/wav/cycle | ✅ |
| Trace (Instr/MEM/MMIO) | `trace.rs` | trace_contract (4), cli trace_parity_dump | ✅ |
| Input (KEYINPUT) | `bus.rs` | halt_latch_and_keys, `--keys`-Skript (cli) | ✅ |
| SWI #6 Div (nativ) | `cpu.rs svc_div` | swi_div_cpu (21), swi_rom_vectors (346), swi_suite | ✅ |
| CLI (gba-cli) | `gba-cli` | cli_parity (7) | ✅ |
| Logging (gta-log) | `gta-log` | logging (2) | ✅ |
| echtes emibios-BIOS booten | `--bios` | **manuell verifiziert** (bootprobe-Examples, Logo-Animation + Handoff) | ⚠️ nicht in Suite |
| JOY/SIO (Multiplayer-Serial) | Registry-deklariert | **keine Funktion** (Stub), keine Tests | ❌ offen |

## 3. ROM-Inventar (`crates/gba-tests/data/`)

`mode3` `mode4` `scroll` `winfx` `affine` `timerscroll` `dma3stream` (PPU-Goldens) ·
`fifo_stress` `psg` `keys` (APU/Input) · `cart_eeprom` `cart_flash` `cart_sram` (Cart-Medien) ·
`swi_div` `swi_div_thumb` (SWI-Suite) · `dummy` (Trace-Golden) · `mmio_table.inc` (C++-Paritätsquelle)

## 4. Paritäts-Gates gegen die Referenzen

1. **C++ `gba-emulator`**: Instr-Traces (cpu_arm/cpu_thumb), MMIO-Tabelle (97), BIOS-Shim-Wörter,
   Savestate-Blob (byte-identisch), Cart-Medien, Frame-Pixel (7/7), Zyklus-Parität.
2. **ECHTES emibios** (`gba_bios.bin`): SWI-Div-Semantik runtime-capturirt (349/349 Paare),
   Boot-Screen-Logo (THUMB-Fix 2392914), Div-by-0-Verzicht dokumentiert.
3. **SWITESTS-ROM**: 346 Div-Vektoren zur Laufzeit extrahiert → `swi_rom_vectors.rs`.

## 5. Bekannte Lücken (ehrlich)

- **SWI-Backlog: 20 Services offen** (CpuSet, CpuFastSet, Dekomprimierung,
  Diff-Filter, AffineSet, numerische SWIs, SoundBias, MidiKey2Freq) —
  priorisiert in `docs/swi-gap-report.md`.
- **PPU Mode 5**: implementiert, aber ohne Golden-ROM (kein Testpfad).
- **JOY/SIO**: nur Registry-Einträge, keine Funktion, keine Tests.
- **emibios-BIOS-Boot**: nur manuell/Example verifiziert, nicht als Regression in der Suite.
- **Multiboot-Protokoll**: nicht abgedeckt.

## 6. Ausführen

```sh
RUSTUP_HOME=/workspace/rust cargo test --release --workspace   # 96/96
```
