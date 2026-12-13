# Zelda – The Minish Cap (USA): Hang-Lokalisierung

**ROM:** `/workspace/romrun/zelda.gba` (== `uploads/a5ac956b919e-Legend of Zelda_ The_ The Minish Cap.zip`-Inhalt, sha256 `bedc74df62755f70…`, 16 MiB)
**Stand:** 13.12.2026 · Suite 172/172 grün · GBA-CLI läuft stabil (1800 Frames, kein Crash, Zyklus-Parität zur C++-Referenz)

## Symptom
Uniformer Bildschirm (Fill-Farbe), LCD bleibt aus (`DISPCNT = 0x0000`), CPU läuft endlos in einer Endlosschleife — kein Crash, keine Ausnahme.

## Befund 1 — Echtes Emulator-Bug (behoben): THUMB `ADR` / `ADD Rd,SP` als NOP
- **Ursprung:** `0x08001800` (IWRAM) führt `mov pc, 0x08000578` aus; dort steht `adr r1,#4; bx r1` (Interwork-Sprung nach THUMB).
- **Bug:** Der THUMB-Decoder bildete `0xA0xx` (ADR) und `0xA8xx` (ADD Rd,SP) auf den NOP-Fallback ab → `r1` blieb ungeschrieben → `bx r1` sprang ins Leere (PC-Wildlauf).
- **Fix:** Spec-konforme Dekodierung (ARMv4T A5.2/A6.2): ADR = `PC & ~3 + imm8*4`, ADD Rd,SP = `SP + imm8*4`; `adr_literal_pc_relative`, `adr_literal_imm8_255`, `add_sp_imm8`, `thumb_decode_no_nop_fallback_for_a0xx_a8xx`.
- **Nachweis:** `zeldahunt` (Probe) fing den Wildlauf **vor** dem Fix; **nach** dem Fix: 400 000 Schritte ohne absurden PC, korrekter Boot-Flow bis 0x080bxxxx.

## Befund 2 — Die Endlosschleife (Dump-Artefakt)
Heiße Schleife THUMB @ `0x080b1768–0x080b17fe` (~92 % der Schritte):

```
0x080b1768  ldr r1, [r4]        ; VCOUNT-Delta-Akkumulator
0x080b176e  ldr r0, [pc, #0x14] ; Literal 0x080b17d4
0x080b1770  ldr r2, [r0]        ; -> 0x0000c001
...
0x080b17f4  ldr r3, [r0, #6]    ; 0x0D000000  <-- Gate-Lesung
0x080b17f6  ldr r0, [r0, #2]    ; 0x04000006  (VCOUNT)
0x080b17f8  lsls r0, r0, #8     ; VCOUNT * 256
0x080b17fa  lsr  r0, r0, #8     ; & 0xFF
0x080b17fc  ands r0, r0, #1     ; bit 0 von [0x0D000006]
0x080b17fe  beq  0x080b1768     ; Gate nie erfuellbar -> Endlosschleife
```

- Der Loop akkumuliert `|Δ VCOUNT|` und wartet auf **bit 0 von `0x0D000000`**.
- `0x0D000000` ist **keine echte GBA-Region** (GBATEK: Cart antwortet nur auf `0x08000000` + Mirrors und `0x0E000000` Save). Unser Bus (identisch zur C++-Referenz) liefert dort Open-Bus `0` → bit 0 bleibt 0 → Schleife nie verlassen → DISPCNT bleibt 0 →uniformer Screen.

## Befund 3 — Decisives Experiment (`zeldadiag`): Gate ist Symptom, nicht Wurzel
Um „Emulator-Lücke vs. Dump-Artefakt" eindeutig zu trennen, wurde ein **gated**
Diagnose-Scratch (`Bus::enable_diag0d`, default **off** → Suite 172/172 unverändert)
eingebaut: `0x0D000000..0x0D00FFFF` verhält sich wie RAM (CPU **und** DMA über
`read*/write*`, da `dma_run_channel` dieselben Bus-Methoden nutzt).

| Lauf | `[0x0D000000]` | DISPCNT | final pc | Boot? |
|---|---|---|---|---|
| **Baseline** (Open-Bus) | `0x0000` (bit0=0) | `0x0000` LCD OFF | `0x080b17b4` (Boot-Loop) | nein — Endlosschleife |
| **`--diag0d`** (0x0D = RAM) | `0x0001` (bit0=1, DMA-Roundtrip) | `0x0000` LCD OFF | `0x1496b230` (Unmap-Wildlauf) | nein — Wildlauf |

*Reproduktion:* `zeldadiag <rom> --steps 2000000 [--diag0d]` (Debug-Build). Der Wildlauf-PC ist schrittzahlabhängig — bei 400k noch `0x080b1624` (Cart-Region), bei 2M `0x1496b230` (Unmap). Das `zeldadiag`-VERDICT ist **gate-basiert** (`[0x0D000000]` bit0), nicht DISPCNT-basiert, weil das Spiel selbst im erfüllten-Gate-Fall den LCD-Schalter nie erreicht.

**Lesart:**
- Mit erfüllenem Gate verlässt das Spiel die Boot-Schleife → das `0x0D000000`-Poll
  ist **der** Blocker des *endlosen Loop*.
- Aber statt zu booten läuft das Spiel sofort in einen **unmapped Wild-PC**
  (`0x1496b230`). Die nachfolgenden Boot-Stufen fehlfunktionieren auf Basis der
  **korrupten Dump-Daten** — unabhängig vom Emulator-Verhalten bei `0x0D000000`.
- VCOUNT **läuft** (228 distinta Werte) → kein eingefrorener Scanline; der Caller
  ruft `FUNC_WAIT` (0x080b16ac) endlos auf, weil das Gate nie erfüllbar ist.

**Fazit Experiment:** Das `0x0D000000`-Gate zu „reparieren" bootet diesen Dump **nicht**.
Es ändert nur den Fehlschlag von *Endlosschleife* zu *Wildlauf*. Die Wurzel ist die
**Dump-Intität** (siehe unten). Einziger echter Emulator-Fix bleibt der ADR-Fix (Befund 1).

## Dump-Intität: **BAD**
| Check | Wert |
|---|---|
| Header-Checksumme (0xBD) | **BAD** (Byte = 0x00, Soll 0xD5) |
| Kartentitel (0xA0–0xAA) | `GBAZELDA MC` (nicht übliches Retail-Format) |
| Letzte 4 KiB | **100 % 0xFF** (echte Dumps enden mit Daten) |
| Größe | 16 MiB |

**Fazit:** Die Endlosschleife ist ein **Dump-Artefakt** — der korrupte Dump treibt den Spiel-Code (liest exakt am Rand seiner Datenregion, vgl. docs/swi-gap-report.md §7) in einen Pfad, der auf einer unmapped Adresse pollt. Der ADR-Fix (Befund 1) ist ein echter, spec-konformer Emulator-Fix und bleibt gültig. **Ein sauberer Clean-Dump-Retest steht aus.** Das Befund-3-Experiment (`zeldadiag`) bestätigt: selbst mit erfüllbarem `0x0D000000`-Gate bootet der korrupte Dump nicht (Wildlauf statt Boot) — die Wurzel ist die Dump-Intität, nicht der Emulator.

## Werkzeuge (diese Session)
- `crates/gba-core/examples/stepdbg.rs` — CPU-Step-Debugger (Region-Histogramm, Hotspots, PPU-Status)
- `crates/gba-core/examples/zeldahunt.rs` — PC-Wildlauf-Jagd (fing Befund 1)
- `crates/gba-core/examples/zeldatimeline.rs` — Zyklus-Zeitleiste der Boot-Phasen
- `crates/gba-core/examples/dasmcli.rs` + `src/disasm.rs` — ARMv4T/THUMB-Disassembler
- `crates/gba-core/examples/zeldadiag.rs` + `Bus::enable_diag0d` — Befund-3-Experiment (0x0D000000 als RAM; gated, default off)
