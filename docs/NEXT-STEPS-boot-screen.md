# Next Steps: Boot-Screen / emibios-Logo-Rendering

> Ziel: Der Emulator soll mit `--bios gba_bios.bin` (emibios) den Boot-Screen
> korrekt animiert rendern (Logo-Einblendung, Wobble, Copper-Fade, Übergabe an
> `ROM_ENTRYPOINT`) — identisch zur emibios-Referenz (Step „obligatorisch für
> Schritt 3“ der Boot-Screen-Aufgabe).

## Status (Stand: Commit b5f5acb)

### Erledigt
- emibios-Integration: `--bios`-Flag, echtes BIOS-Laden in `bus.rs`
  (`bios_loaded`, `bios: [u8; 0x4000]`), Shim bleibt als Fallback.
- Thumb-Decoder-Fixes: BL/BLX lr-Bit, ADD/SUB 3-Operand, ADD/CMP/MOV-Decode.
- LDRH/STRH (Halfword, IMMEDIATE + REGISTER offset) in Rust-`cpu.rs`
  vorhanden (op11 0xC..=0x11, `kind = op11 >> 1`), strukturell == C++-Referenz.
- Referenz-Montage & Eigen-Renders bei mehreren Frame-Counts erzeugt
  (`/workspace/.tmp/emibios/`, Render-PNGs im Workspace).
- Symptom lokalisiert: **Logo wird nur teilweise gerendert** (Einblend-Phase
  unvollständig); Wobble-/Copper-Pfad noch nicht verifiziert.

### Offene Befunde (aus Diagnose-Lauf)
1. **DMA-HBlank-Animation**: emibios armt DMA0 (Wobble → BG0HOFS) und DMA3
   (Copper → Palette[1]) an; im Emulator-Lauf feuern die Transfers nicht wie
   erwartet → prüfe DMA-Register-Block (DMA_BASE 0x040000B0, 7-stellig!).
2. **STRH-Palette-Update**: Copper schreibt Palette via Halfword-Stores;
   Halfword-Schreibpfad (`bus.write16`) gegen Golden-Dump verifizieren,
   nicht nur gegen den eigenen Decoder.
3. **Animations-Parameter** (aus `boot_screen.s`):
   - `BS_ANIM_FRAMES = 96` (= 2*32 + 16*2), `BOOT_TOTAL_FRAMES = 265`,
     `BOOT_FRAME_TRIM = 0`.
   - Wobble: freq=3, shift=12, speed=5, env0=384, decay=3.
   - Copper: freq=4, speed=4.
   - Phasen: `.an_reveal` (32 Zeilen) → optional Fade → `.an_converge` →
     Handoff per `bx r3` → `ROM_ENTRYPOINT`.
   - Farben: `COL_GRAY = 0x6338` (Backdrop ~197,202,193),
     `COL_BLACK = 0x0862` (~20,24,20), `BGPAL = PAL_START`.
4. **Log-Asset**: 169×37, 4bpp-Paletten-Modus, Palette nur Schwarz/Weiß.
   Tile-Fetch-Adresse im Mode-0/1-Pfad prüfen (Wrap in OBJ-/BG-Bereich,
   siehe Lesson: `base + Nr*tileBytes % areaSize`).

## Nächste Schritte (Reihenfolge)

1. **Trace-Harness** (`GBA_TRACE_INSTR` / `trace_instr`-Hook) für einen
   Boot-Screen-`--bios`-Run: erste ~2000 Instrs nach
   `/workspace/.tmp` loggen (NICHT /tmp — tmpfs 256 MB!).
2. **DMA-Check**: nach jedem Boot-Frame-Start Registerwerte an
   0x040000B0+12*k auslesen und gegen die emibios-Quelle spiegeln;
   sicherstellen, dass Test-/Debug-Adressen 7-stellig sind.
3. **Halfword-Parity-Test**: kleines ROM, das via STRH Palette schreibt;
   Goldwerte aus dem echten BIOS-/emibios-Verhalten ableiten, nicht aus
   der eigenen Implementierung (Lesson: zirkuläre Parity-Tests vermeiden).
4. **Frame-Vergleich**: Renders bei Frame 10/30/50/60/90/265 gegen die
   emibios-Referenzmontage; Pixel-Diff-Tool verwenden.
5. **Erst danach** Golden-PNG + Zyklus-Gate erweitern (Drive-Protokoll der
   Referenz-CLI 1:1 reproduzieren: absolutes Budget `frames × kFrameCycles`).

## Harte Regeln (aus Lessons)
- Adress-Konstanten numerisch gegen Referenz prüfen (7 vs. 8 Hex-Stellen!).
- Große Logs nur nach `/workspace/.tmp`.
- Generierte Wort-Arrays programmatisch diffen, nie abtippen.
- Vor Perf-/Paritätsvergleichen Build-Flags + ≥5 Läufe (Median) prüfen.
- Goldens/Savestates byte-identisch gegen C++-Referenz, nie nur Round-Trip.
