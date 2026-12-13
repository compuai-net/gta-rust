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

---

## ✅ GELÖST (2026-12-13, Commit nach b5f5acb)

### Root-Cause: THUMB LDR/STR Immediate-Offset-Skalierung
Der eigentliche Bug war **nicht** im DMA-/Copper-Pfad, sondern im **THUMB-Decoder**
(`crates/gba-core/src/cpu.rs`): `LDR/STR [Rn, #imm5]` skalierte den Offset mit
`imm5 * 4` für **alle** Transferbreiten. Laut ARM-Spec gilt:
- **Word** (B=00): Offset ×4
- **Byte** (B=01): Offset ×1
- **Halfword** (B=10): Offset ×2

emibios `boot_screen.s` schreibt Palette/CNT via `strh r1, [r6, #0xa]` und
`strh r1, [r6, #0x2e]` (r6 = DMA_BASE `0x0400_00B0`). Mit der ×4-Skalierung
landeten die Writes bei `0x0400_00C4` (= base + 0x14) statt bei
`0x0400_00B4`/`0x0400_00BE` → **DMA CNT_H wurde nie korrekt rearmed** →
keine Transfers → Logo blieb als Fragmente auf grau stehen.

**Wichtig:** Der Bug war in **C++ und Rust identisch** (C++ `src/core/cpu.cpp`
Zeile ~916: `imm5 * 4u` für alle Breiten). Die Golden-Tests deckten ihn nie ab,
weil kein Golden-ROM den THUMB-Halfword-Immediate-Pfad im BIOS-Kontext auslöst.

### Fix
`crates/gba-core/src/cpu.rs`: breitenabhängige Skalierung
(`kind = op11 >> 1`: 6=Word→×4, 7=Byte→×1, sonst Half→×2). Diff: +11/−2.

### Verifikation
- **bootprobe2** (`cargo run -p gba-core --release --example bootprobe2 -- <rom> <bios>`):
  Palette-/CNT-Writes landen jetzt auf den korrekten DMA-Adressen; Boot-Screen
  rendert Wobble + Copper-Fade + Handoff an `ROM_ENTRYPOINT`.
- **Regression-Test** `crates/gba-tests/tests/thumb_imm_offsets.rs` (6 Tests):
  pinnt Word/Byte/Half-Immediate-Offsets (incl. der emibios-Muster
  `[r6, #0xa]`/`[r6, #0x2e]`) — würde den Bug sofort wieder auffliegen lassen.
- **Volle Suite: 50/50 grün** (golden_render 7/7 pixel-exakt, cpu_thumb, cpu_arm,
  + 6 neue Regressionstests). Golden-Sets unverändert byte-identisch.
- **C++-Referenz**: identischer Fix in `gba-emulator/src/core/cpu.cpp` nötig,
  falls der C++-Emulator jemals echtes emibios-BIOS laufen lassen soll
  (der C++-Shim umgeht den Pfad derzeit). *Nicht in dieser Session geändert.*

### Lesson (gespeichert)
THUMB-Immediate-Offsets **niemals** uniform ×4 skalieren — breitenabhängig
(Word ×4 / Byte ×1 / Half ×2). Paritäts-Tests gegen den eigenen Decoder sind
zirkulär; Goldwerte aus SPEC/echtem BIOS ableiten.
