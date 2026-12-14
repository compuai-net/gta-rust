# Yoshi's Island / Super Mario Advance 3 (EU): BIOS-less-Freeze-Analyse

**ROM:** `/workspace/romrun/Super Mario Advance 3 - Yoshi's Island (Europe) (En,Fr,De,Es,It).gba`
(8 MiB, Titel `SUPER MARIOC`, Code `A3AP`, `checksum=BAD` — Dump-Intität siehe swi-gap-report §7)
**Stand:** 14.12.2026 · **WIP (uncommitted):** DMA-Hardware-Semantik + EEPROM-8K-Puffer

## Zusammenfassung
- **Behoben (WIP, verifiziert):** DMA-Transfer-Semantik (`CNT_LO` hardware-genau statt C++ `cntL+1`)
  + EEPROM-Puffer 512→8192 (mGBA-Parität). Damit **bootet** das Spiel und erreicht das
  Language-Menü (vorher: „Your saved data is corrupted."-Screen bei State 9).
- **Verbleibend:** Das Spiel friert im Language-Menü ein — rendert nur Rahmen + Union-Jack
  (kein Titel, keine Sprachnamen, olivgrüner Hintergrund fehlt). Der Freeze ist
  **pfad-unabhängig** (BIOS-less == `--bios`, md5-identisch) → Core-Emulator-Problem.

## 1. Symptom + Frame-Progression (WIP-Build, BIOS-less)
| Frame | PNG | Inhalt |
|---|---|---|
| f60  | 1558 B | „-Nintendo- Presents" |
| f120 | 12587 B | Rahmen + Union-Jack (Menü teilweise) |
| f180–f600 | 12599 B (md5 `7319c9…` stabil) | **Freeze**: Rahmen + Union-Jack |

mGBA Ground-Truth (`/workspace/.tmp/mgba_yos/yos_fresh.png`, 1664 B): voller
„Choose a Language"-Screen (olivgrüner Hintergrund, Titel, Union-Jack + 5 Sprachen, blauer Rand).

## 2. Befund 1 — DMA-Semantik (WIP, verifiziert)
- **C++-Referenz** modelliert `transfers = CNT_LO + 1`. **mGBA/Hardware** (`GBADMAReload`,
  dma.c:81-93): `transfers = CNT_LO` (dma3: 0→0x10000; dma0-2: `& 0x3FFF`, 0→0x4000).
- **Nachweis:** Yoshi-EEPROM-DMA-Trace — 17 getaktete Bits / readAddress 128 (mGBA)
  vs 18 / 256 (`cntL+1` → „corrupted"-Screen).
- **A/B-Test** (`yossm`-Probe, WIP gestasht vs. angewandt):
  - OHNE WIP (`cntL+1`): State-Machine bleibt bei State **9** → „Your saved data is corrupted."
  - MIT WIP (`CNT_LO`): State **9→5** (Frame 3) → Language-Menü-Rendering (teilweise).
- → Der DMA-Fix ist korrekt und bringt das Spiel weiter. **Nebeneffekt:** 4 C++-Parität/Golden-Tests
  brechen (siehe §5) — unresolveder Fork.

## 3. Befund 2 — Freeze-Charakterisierung (Menu-Rendering)
Live-Instrumentierung (`yosvb`-Probe + `GBA_FT`-Flag-Trace in bus.rs):
- **Kein Hard-Deadlock:** Der Haupt-Loop zyklisiert normal. VBlank-IRQ feuert; das Frame-Flag
  `0x030069bc` (Bit 0) wird vom VBlank-Handler (`pc=0x08001f62`) gesetzt und von der
  Warte-Funktion (`pc=0x08002c38` / `0x08002c50`, `[r5] &= 0xfffe`) gelöscht. Frame-Sync funktioniert.
- **State-Byte** `0x03006af6` wird nur **zweimal** geschrieben: State 9 (`pc=0x08002488`),
  State 5 (`pc=0x08003546`, in Funktion `0x0800352c`). Danach nie wieder → State bleibt 5.
- **State-5-Handler** (`0x08001a94`, Thumb) läuft pro VBlank; baut OAM-DMA ch3 auf
  (SAR=0x03005a00 → DAD=0x07000000/OAM, CNT_L=0x0100, 32-Bit). Dieser **läuft durch**
  (bei Freeze CNT_H=0x0400, Enable-Bit cleared nach Abschluss). Sound-FIFO-DMA ch1/ch2
  (Special-Timing) bleiben enabled (t3).
- **Poll-Schleife** am Freeze (`0x08002c40`): `ldrh r1,[r2]; ands r0,r1; beq` — wartet auf Bit 0
  von `r2=0x030069bc`. Diese Schleife **zyklisiert** (Frame-Sync), ist also nicht die Freeze-Ursache.
- **Renderingsbefund:** Sprite-Layer (Union-Jack, Rahmen) gerendert; **Hintergrund/Titel/Namen nicht**.
  Freeze pfad-unabhängig (BIOS-less == `--bios`, md5-identisch) → Core-Emulator (PPU/DMA/Timing),
  nicht der BIOS-less-SWI-Brücke.

## 4. Offene Frage — warum stockt das Menu-Rendering?
Das Spiel hat die Sprite-Layer gerendert, aber Hintergrund/Titel/Namen nicht. Vermutlich wartet
das Spiel auf eine Bedingung (DMA-Completion, Tilemap-/Paletten-Upload oder Timing) **vor** dem
Hintergrund-Upload. **Nicht abschließend geklärt.** Erforderlich: mGBA-Zstandsvergleich am
Freeze-Punkt (DMA/VRAM/Palette/DISPCNT) oder tiefes RE des Menu-Rendering-Routiners.

## 5. Erledigter Fork — DMA-Hardware-Genauigkeit (2026-12-14)
**Entschieden: Option (a)** — Hardware-Genauigkeit behalten. Die C++-Referenz ist
nicht mehr maßgeblich (User-Entscheidung 2026-12-14: „C++ ist tot"); Ground Truth
sind GBATEK (Nocash) + mGBA-Quellcode.

**Umsetzung (committiert):**
- `dma.rs: transfers(channel)` — CNT_L = Anzahl der Transfers (0 = Max):
  ch0–2 `CNT_L & 0x3FFF`, 0 → 0x4000; ch3 volles 16-Bit-CNT_L, 0 → 0x10000.
  Entspringt mGBA `dma.c: GBADMAReload`. Das alte `(cntL + 1)` schrieb bei jedem
  DMA **ein Unit zu viel** — die Ursache des Crash-Bandicoot-XS-Tile-Noise
  (Palette/EWRAM-Quellenfenster überliefert).
- Test-ROMs neu generiert aus den Generatoren in `crates/gba-tests/roms/`
  (`gen_cart_test.py`, `gen_dma3stream_test.py`, `gen_fifo_stress_test.py`):
  `sub r2, r2, #1` entfernt → `CNT_LO = transfers`.
- `cart_save.rs: arm_dma3` schreibt `CNT_L3 = transfers` (nicht mehr `transfers - 1`).
- Regressionstest `bus_mmio.rs: dma_transfer_count_is_exact_not_plus_one`
  (Reine Zähler-Dekodierung + End-to-End dma0/dma3).
- Suite: **212/212 grün** (Goldens konsistent).
- **Crash Bandicoot XS mit `--bios`:** 600 Frames → sauberer UNIVERSAL-Intro-Screen
  (Globe/„UNIVERSAL INTERACTIVE"/Sternenhimmel), **kein Tile-Noise mehr**.

## 6. Texture-Test-ROM + Palette-Word-Bug (2026-12-14)
Als Repro für die Bug-Klasse „DMA schreibt ein Unit zu viel" wurde
`data/texture_test.gba` (Generator `roms/gen_texture_test.py`, Test
`tests/dma_texture.rs`) hinzugefügt:
- **Phase 1:** DMA3 32-Bit, CNT_L3 = 64 → exakt 256 B Textur nach VRAM 0x06010000,
  Sentinel-Guard 0x5A5A5A5A×4 bei 0x06010100 (direkt hinter dst — beim alten +1
  Bug würde das 65. Unit den Guard überschreiben).
- **Phase 2:** DMA3 16-Bit, CNT_L3 = 16 → exakt 32 B Palette nach 0x05000200,
  Guard 0x3C3C3C3C×2 bei 0x05000220.
- ROM prüft selbst (Verdikt als Roh-Bits nach EWRAM 0x02000200: 1=Phase1, 2=Phase2)
  und füllt den Mode-3-Screen grün (PASS) / rot (FAIL) — der Fill endet bei
  0x06010000, damit Textur + Guard für die unabhängigen Test-Assertions
  beobachtbar bleiben.

**Der Test deckte einen zweiten Hardware-Genauigkeits-Bug auf:** `Bus::read32` /
`Bus::write32` für den Palette-Bereich griffen nur **ein** Entry (`v as u16` bzw.
einzelnes `as u32`) und verworfen damit das hohe Halfword. mGBA
`memory.c: LOAD_PALETTE_RAM / STORE_PALETTE_RAM`: 32-Bit-Zugriff liest/schreibt
das **volle Word** (zwei u16-Entries), Adresse maskiert mit
`(GBA_SIZE_PALETTE_RAM - 4) = 0x3FC`. Fix in `bus.rs` + Regressionstest
`bus_mmio.rs: palette_word_access_is_full_word` (Word-Roundtrip, 0x3FC-Grenze,
DMA3-32-Bit-Pfad). Phase 2 der Texture-ROM schlug vorher mit Verdikt 0x0002 fehl
(Guard-Halbwert 0x0000), nach dem Fix: Verdikt 0, grüner Screen.

## 7. Offen
- BIOS-less-Freeze (LR-Bank-Korruption im IntrWait-Park/Wake-Pfad): siehe
  `docs/crash-bandicoot-xs-freeze.md` — bewusst nicht implementiert
  (Paritätsrisiko gegen den `--bios`-Retail-Pfad).

## Anhänge — Debug-Werkzeuge (untracked, uncommitted)
- `crates/gba-core/examples/yosvb.rs` — VBlank-Dynamik-Probe (State/DISP/IE/IF/IME/DMA pro Frame
  + Freeze-Register-Dump + PC-Loop-Detect).
- `yossm.rs` / `yossm2.rs` — State-Machine- bzw. Disasm-Probes.
- `bus.rs` — env-gaterter Flag-Trace (`GBA_FT=1`) auf `0x030069b8..0x030069c0` + State-Byte
  `0x03006af6`. **Debug-Scaffolding — vor einem Commit entfernen.**
