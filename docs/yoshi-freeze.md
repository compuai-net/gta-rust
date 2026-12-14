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

## 5. Offener Fork — DMA-Hardware-Genauigkeit vs C++-Parität
Der WIP-DMA-Fix (hardware-genau) lässt 4 Tests brechen, die gegen C++-Goldens laufen:
- `png_wav_cycle_parity_all_roms`, `dma3stream` (Framebuffer/Zyklen vs C++-Golden)
- `cart_save_media_parity` (assert `ck.n == 96`)
- `cart_rom_persistence_green_blue` (EEPROM-Puffer 0xFF-Header)

**Ursache:** Die Test-ROMs (`gba-emulator/tests/asm/gen_cart_test.py`, `gen_dma3stream_test.py`)
setzen `CNT_LO = transfers - 1` (`sub r2, r2, #1`, alte `cntL+1`-Konvention). Unter
Hardware-Semantik clockt der DMA ein Transfer zu wenig.
**Optionen:**
- **(a) Hardware-Genauigkeit behalten** (korrekt für echtes GBA-Verhalten): Test-ROMs neu
  generieren (`sub r2, r2, #1` entfernen → `CNT_LO = transfers`), Goldens neu aufzeichnen,
  C++-Referenz angleichen bzw. Paritäts-Test anpassen. Keystone 0.9.2 verfügbar.
- **(b) C++-Parität behalten:** WIP zurücknehmen → Yoshi bleibt beim „corrupted"-Screen.

## 6. Nächste Schritte (Empfehlung)
1. **DMA-Fix absichern** (§5a): Test-ROM-Regenerierung + Golden-Adaption → verifizierte
   Progression committ-fähig machen (Suite muss wieder grün).
2. **Menu-Freeze jagen:** mGBA-Zstandsvergleich am Freeze-Punkt oder DMA-Instrumentierung
   (welcher Transfer / welche Bedingung fehlt).

## Anhänge — Debug-Werkzeuge (untracked, uncommitted)
- `crates/gba-core/examples/yosvb.rs` — VBlank-Dynamik-Probe (State/DISP/IE/IF/IME/DMA pro Frame
  + Freeze-Register-Dump + PC-Loop-Detect).
- `yossm.rs` / `yossm2.rs` — State-Machine- bzw. Disasm-Probes.
- `bus.rs` — env-gaterter Flag-Trace (`GBA_FT=1`) auf `0x030069b8..0x030069c0` + State-Byte
  `0x03006af6`. **Debug-Scaffolding — vor einem Commit entfernen.**
