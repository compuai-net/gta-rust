# Crash Bandicoot XS (ACQP) — CPU- & Texturen-Monitoring: Bug-Evaluation

Stand: 2026-12-14. ROM: `/workspace/romrun/crash.gba` (8 MiB, Titel `CRASH`, Maker `AC`).
Ground Truth: mGBA-Core (`/workspace/mgba-probe/`). BIOS: `crates/gba-tests/bios/emibios_gba_bios.bin`.

## 1. Werkzeuge (dieser Lauf)

| Tool | Seite | Zweck |
|---|---|---|
| `crashlog` | uns, BIOS-less | Freeze-Detektion + CPU-/MMIO-/Instr-Ring-Dump |
| `texrig` | uns, emibios | DMA/CPU-Uploads je VRAM-Region, DISPCNT-Timeline, CSV (900 Frames) |
| `vramdump` / `regdump` | beide Seiten | VRAM+Register / IO+Palette+VRAM Rohdumps, identisches Layout |
| `ppucmp` | uns (**neu**, dieser Lauf) | rendert einen fremden Zustand (Register+VRAM aus Dump) auf UNSEREM PPU |
| `mgba-probe` / `vramdump` / `ppu_full` | mGBA | Ground-Truth-Render + Dumps |

## 2. CPU-Monitor (BIOS-less, 900 Frames)

- **Hard-Freeze bei Frame 33** (fb-Hash 30 Frames stabil; Zyklen 11 659 209).
- Zustand im Freeze: `pc(fetch)=0x0C`, `r14=0x0C`, `thumb=false`, `cpsr=0x01000092`;
  `DISPCNT=0x1444` (LCD **off**), `IE=0x0005 IF=0x0D` (IRQ pending), `POSTFLAG=01`,
  DMA1 `busy/enable` (SAR=0x03001b80 → DAD=0x040000a0, CNT_HI=0xb660).
- Damit ist der dokumentierte Root Cause (LR-Bank-Korruption im IntrWait-Park/Wake-Pfad,
  `docs/crash-bandicoot-xs-freeze.md`) **bestätigt und unverändert offen**.
  Der Fix-Kandidat (§10.2 Bank-Save/Restore beim Exception-Return) bleibt bewusst nicht implementiert.
- Konsequenz: Der User-Clip (zeigt Spiel-Fortschritt) stammt **nicht** aus dem BIOS-less-Pfad.

## 3. Texturen-Monitor (emibios, 900 Frames, `texrig.csv`)

- `tiledata` DMA-Uploads: **9 025 878 B**; ab Frame 400 stabil **19,2 KB/Frame**.
- `tilemap` DMA-Uploads: **0 B** — die Tilemap wird ausschließlich per **CPU-Writes** geschrieben.
- `pal` (Palette): 90 480 B, letzter Hash-Wechsel bei **Frame 430** (danach statisch).
- `oam`: 131 582 B. DISPCNT-Writes: 303. `dropped=0`.
- Szenen-Reihe DISPCNT: `0080→0100→0000→…→1444 (f272)→0040 (f427)→0140 (f430)→0541 (f492)→1141 (f773)`.
- mGBA sees dieselbe Reihe (`0000→1444→0140→0541 (F240–480)→1141 (ab F540)`),
  aber **~250 Frames früher** ⇒ gemessener Drift zwischen den Emulatoren (IRQ/VBlank-Timing).
  Frame-gleiche Vergleiche ohne Szenen-Anker sind daher irreführend.

## 4. Ground Truth (mGBA)

- Affine-Phase `DISPCNT=0x0541` (Bit 10 = BG2-Affine an) = **F240–480**: rendert das
  **saubere UNIVERSAL-Logo** (grauer Globus + Text) über Starfield.
- Ab F540 (`1141`): Crash-fliegt-Szene, danach VV-Logo. **Nie** Tile-Rauschen.

## 5. Dekomposition bei gleichem Spiel-Event

Anker = onset der Affine-Phase; +100 Frames jeweils: **uns f592 vs mGBA F340**
(mGBA-Log hat 60-Frame-Raster ⇒ Anker ±20 Frames, gemässigte Genauigkeit).

1. **VRAM-Diff (gleicher Moment): 1 028 B / 1,05 %**
   - Block `0x00000` (Tile-Data): 428 B (2,61 %)
   - Block `0x0C000` (Tilemap): 532 B (3,25 %)
   - Block `0x10000` (Streaming-Tiles): **2 B (0,01 %)** — praktisch identisch.
2. **`ppucmp` (unser PPU + mGBA-VRAM + unsere Register): Logo-Struktur korrekt**
   (Globus-Geometrie, Textposition) — aber falsche Grundfarben + Fringing an den Glyphen.
   ⇒ **Der PPU-Renderer (Geometrie/Affine-Matrix/Tilemap-Mapping) ist nicht die Fehlerquelle.**
3. **DISPCNT Bit 10 erzwungen aus** (sonst unser Zustand): **Rauschen verschwindet**
   (nur Starfield). ⇒ Das Rauschen wird von **BG2 im Affine-Modus** getragen.
4. DISPCNT Bit 12 erzwungen an: Rauschen farbig veränderte (Cyan) + wenige rote Pixel
   ⇒ OBJ-Pfad lebt von unserer (abweichenden) OAM.
5. **Palette-Diff gleicher Moment: 358/1024 B (35 %)** — Erklärungsanteil für die
   falschen Grundfarben im Patch-Render; nicht weiter byte-isoliert (Upload-Phase vs Korruption offen).
6. IO-Vergleich gleicher Moment: **DISPCNT und BGCNT0–3 identisch**; VCOUNT/DISPSTAT
   Lesephase-abhängig; Affine-Matrix-Register (BG2PA…D/BG2X/Y) **nicht vergleichbar**,
   weil `ppu_full` (mGBA) unbenutzte IO-Register als `0x30b8` zurückliest (Limitation).

## 6. Evaluation — Root-Cause-Kette

1. **BIOS-less:** LR-Bank-Korruption → CPU-Deadlock bei Frame 33 (`pc=0x0C`). Bestätigt, offen.
2. **emibios-Pfad:** Spiel läuft, driftet ~+250 Frames gegenüber mGBA (IRQ/VBlank-Timing).
3. **Das vom User gesehene Rauschen:** In der legitimen Affine-Phase (`DISPCNT=0x0541`,
   Bit 10 — von mGBA bestätigt) streamt das Spiel 19,2 KB Tiles/Frame per DMA und die
   Tilemap per CPU-Writes. Unsere VRAM weicht im gleichen Moment um ~1 % ab
   (532 B Tilemap + 428 B Tile-Data) und die Palette um 35 %. **BG2-Affine sampelt diese
   Region mit Rotations-/Skalierungsmatrix und amplifiziert die ~800 abweichenden Bytes
   plus Palette-Mismatch zu dem dichten orange/grün/blauen Tile-Rauschen** des User-Clips
   (Bit-10-off-Test: Rauschen verschwindet vollständig).
4. **Ursprung der 1 %-VRAM-Abweichung NICHT abschliessend isoliert.** Kandidaten:
   (a) CPU/DMA-Write-Interleaving innerhalb eines Frames (Timing-Genauigkeit gegenüber
   mGBA; die Tilemap-Writes sind CPU-getrieben und damit timing-sensitiv),
   (b) Spiel-Zweige auf einem Timing-Register (VCOUNT/DISPSTAT), das wir phasenversetzt
   zurückgeben. Beides bleibt offen; beide Testsätze sind in §5 dokumentiert.

## 7. Limitationen

- mGBA `ppu_full` IO-Block unzuverlässig (unused reads = `0x30b8`); nur DISPCNT/BGCNT0–3 verwertbar.
- Szenen-Anker ±20 Frames (60-Frame-Raster im mGBA-Log).
- Palette-Diff nicht byte-isoliert (Upload-Phase vs echte Korruption offen).
- Keine Verifikation auf echter Hardware oder zweiter VM.

## 8. Reproduktion

```sh
cd /workspace/gta-rust
# CPU-Monitor (BIOS-less)
./target/release/examples/crashlog /workspace/romrun/crash.gba --frames 900 --thresh 30 --log /tmp/crashlog.txt
# Texturen-Monitor (emibios)
./target/release/examples/texrig /workspace/romrun/crash.gba crates/gba-tests/bios/emibios_gba_bios.bin \
    /tmp/texrig.log 900 --csv /tmp/texrig.csv --hash
# Same-Moment-Dekomposition (Affine-Onset +100)
./target/release/gba-cli --rom /workspace/romrun/crash.gba --bios crates/gba-tests/bios/emibios_gba_bios.bin \
    --frames 592 --png /tmp/ours_592.png
./target/release/examples/vramdump /workspace/romrun/crash.gba crates/gba-tests/bios/emibios_gba_bios.bin /tmp/vr_ours_592.bin 592
/workspace/mgba-probe/vramdump /workspace/romrun/crash.gba 340 /tmp/vr_mgba_340.bin dummy
./target/release/examples/ppucmp /workspace/romrun/crash.gba crates/gba-tests/bios/emibios_gba_bios.bin \
    /tmp/patch.rgb 592 /tmp/vr_mgba_340.bin            # unser PPU + mGBA-Daten
./target/release/examples/ppucmp ... --keep-regs --keep-vram --force-dispcnt 0141   # Bit10 aus
```
