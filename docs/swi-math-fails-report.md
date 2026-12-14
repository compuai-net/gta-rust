# SWITESTS MATH-Fails — Analyse & Fix (Carry-Routing + Divide-by-Zero)

Stand: 2026-12-14 · Suite-ROM: `test_rom.gba` (emibios `rom/main.zig`, SHA256 `16605f8d…512`)

## 0. Auftrag

„Halte den Report fest und evaluire nächste Schritte. Fangen wir mit den
Math-Fails an." — Klassifikation der MATH-Fails der SWITESTS-Suite, Root-Cause
der `--bios`-Value-Fails, Fix + Verifikation, Restkategorien + Next Steps.

## 1. Ausgangslage (vor diesem Fix)

| Modus | summary | MATH-Div | MATH-DivArm |
|-------|---------|----------|-------------|
| native      | 150/531 |  7/17 | 1/4 |
| `--bios`    | 135/531 |  7/17 | 0/4 |

Die MATH-Suiten fielen in **zwei klar getrennte Kategorien**:

1. **Value-Bugs** (falsche Register-Inhalte) — nur `Div` (zero-divisor) und,
   unter `--bios`, zusätzlich der komplette Div-Sweep + Overflow.
2. **Timing-Pins** (`cyc[…]`, exakte Zykluszahlen) — über alle MATH-Suiten.

## 2. Root-Cause der `--bios`-Value-Fails: Carry-Routing im Data-Processing

### Symptom
Unter `--bios` (emibios läuft real auf unserer CPU):
- `Div`-Sweep: **243/361** Cases failed (native: 0).
- `overflow r0` (INT_MIN/-1): `0x80000001` statt Pin `0x80000000` — **+1**.
- `zero[]`: `div(0,0)→r0=2,r1=1`, `div(1,0)→r0=2,r1=2` — **+1** für `num∈{0,1}`;
  `div(-1,0)` korrekt. Signatur: **+1 nur für nicht-negative num**.

### Mechanismus (emibios `src/swi/math/div.s`, Epilog)
```arm
eors r1, r0, r12, asr #32   @ Shifter-Carry = Vorzeichen von r12
adc  r1, r1, #0             @ addiert diesen Carry konditional
```
Der Epilog lebt vom **Shifter-Carry** (= Signbit des verschobenen Register(s)).
Für `num≥0` muss der Carry 0 sein; ein veralteter Carry=1 addiert +1 → exakt die
beobachtete Signatur.

### Ground Truth (mGBA `src/arm/isa-arm.c`)
- `_neutralS` (logische Ops **AND/EOR/ORR/BIC/MOV/MVN/TST/TEQ**):
  `cpsr.c = shifterCarryOut` — der Carry kommt aus dem **Shifter**.
- `_additionS`/`_subtractionS` (ADD/ADC/SUB/RSB/SBC/RSC/CMP/CMN):
  `cpsr.c` = ALU-Carry/Borrow.
- `_shiftASR` immediate=0 (unser `ASR#32`): `shifterCarryOut = ARM_SIGN(rm)`
  (`gprs` ist `int32_t` → arithmetisch → 0/0xFFFFFFFF). Deckung mit unserem
  `barrel_shift` (Result **und** Carry) — verifiziert.

### Bug in gta-rust (`cpu.rs` `data_processing`)
`AND/EOR/ORR/BIC` (op 0,1,12,14) landeten im **ALU-Carry-Zweig**
(`op <= 0b0111 || op >= 0b1010` → `c_out`). Für logische Ops ist `c_out` =
`carry_in` (kein arithmetischer Carry) → **veralteter Carry** statt
Shifter-Carry. `EORS …, asr #32` behielt den falschen Carry.

## 3. Fixes

### Fix A — `cpu.rs` `data_processing`: Carry-Routing nach Anweisungstyp
Neutral/logische Ops (`0b0000..=0b0001 | 0b1000..=0b1001 | 0b1100..=0b1111`)
nehmen `shifter_carry`; arithmetische Ops (`SUB..RSC, CMP, CMN`) behalten
`c_out/v_out`. Regressionstest `eors_shifted_register_takes_shifter_carry`
(Shifter-Carry für positiv/negativ + ALU-Carry für ADDS unverändert).

### Fix B — `cpu.rs` `svc_div`: Divide-by-Zero-Pins (native Bridge)
emibios `div.s` `.div_by_zero → .div_q01` (retail-kompatibel):
`Divisor==0`, `|Number| ≤ 1` → `(r0 = sign-applied 1, r1 = Number, r3 = 1)`;
`|Number| ≥ 2` → Hang (`.div_freeze`). Wir reproduzieren den Returning-Case
exakt (Pins aus `tests/math/swi_div_test.zig`); der Hang-Case bleibt
Registers-unchanged (dokumentierte Deviation — kein Test/Spiel relies auf einen
Div-by-Zero-Hang; ein Hang der Bridge würde einen debuggbaren Zustand einfrieren).
Regressionstest `svc_div_divide_by_zero_pins`.

### Test-Referenz korrigiert — `swi_rom_vectors.rs`
`retail_div` codierte dieselbe *falsche* Vereinfachung (`b==0 → (a,b)`) wie das
alte `svc_div` → der Paritäts-Test `svc_div_matches_switests_rom_suite` war
**zirkulär** und hat den Zero-Div-Bug verschleiert. Der Referenz-Zweig jetzt auf
die verifizierten echten Pins gesetzt (`swi_div_test.zig` / emibios, nicht aus
`svc_div` abgeleitet).

## 4. Verifikation

| Check | Vorher | Nachher |
|-------|--------|---------|
| Workspace-Suite | 213 ok | **217 ok, 0 failed, 0 panicked** |
| `swisuite` native | 150/531 (Div 7/17) | **156/531 (Div 13/17)** |
| `swisuite --bios` | 135/531 (Div 7/17, DivArm 0/4) | **142/531 (Div 13/17, DivArm 1/4)** |
| Castlevania HoD `--bios` 600f | KONAMI-Logo | **KONAMI-Logo ✓** (exit 0, 168537610 cyc) |
| Zelda Minish Cap `--bios` 600f | weiß (1197 B) | **weiß (1197 B)** — dokumentierte praexistente Lücke, unverändert |

Fix A ist core-CPU; die kommerziellen ROMs (Castlevania rendert, Zelda exit 0 +
korrekter Frame/Cycle-Budget) sind die Regressions-Kanarien — beide unversehrt.

## 5. Restliche MATH-Fails (Kategorisierung)

### 5.1 Timing-Pins (`cyc[…]`) — beide Modi, per Design nicht fixbar native
Die Pins messen emibios' fix-zyklische Shift-Loops + Harness-Overhead (z. B.
`div(0x12345,7)=270`). Die native Bridge ist O(1) (`meas=5`) — Timing-Pins sind
im Native-Modus **per Design** nicht erreichbar. Unter `--bios` läuft der echte
Loop, weicht aber um Konstanten (−3…−36, nicht konstant) von den Pins ab
(Pins likely auf mGBA aufgezeichnet) → Zyklus-Abgleich-Befragung, eigener Strang.
Betroffen: Div 4, DivArm 3, Sqrt 3, ArcTan 3, ArcTan2 3, BgAffine 1.

### 5.2 `ObjAffineSet` — KORREKTUR (verifiziert): kein Value-Bug, 25/26 in beiden Modi

Die frühere Annahme („`--bios` 13/26, alle Outputs `meas=0`, eigener Value-Bug")
lässt sich mit dem aktuellen Binärstand **nicht** reproduceen. Verifizierter
Ist-Zustand (Case-Dump `swisuite --cases 5`, Release-Build vom aktuellen
Quellstand; native **und** `--bios`):

- **ObjAffineSet = 25/26 sowohl nativ als auch unter `--bios`.** Sämtliche
  Value-Cases (`structure`, `ang 0x00/0x20/0x40/0x80/0xC0` × pa/pb/pc/pd,
  `stride` pa–pd) liefern `exp == meas` (z. B. 256, 181, 4294967115 = −181).
- Einziger Fail: `case[25] "cyc"` — ein **Timing-Pin** (Pin 169; nativ `meas=5`
  = O(1)-Bridge, `--bios` `meas=95` = echter Loop). Das ist die in §5.1
  beschriebene Timing-Pin-Kategorie, **kein** Value-/Carry-/Flag-Bug.

Damit entfällt „ObjAffineSet `--bios` Zero-Output" als Value-Bug: die
Affine-SWI rechnet unter `--bios` **korrekt**; es bleibt nur der Zyklus-Timing-
Abgleich (§5.1 / §6.2).

**Verifizierter Gesamtstand (direkt gemessen, `--cases`/Summary):** nativ
**160/531**, `--bios` **158/531**. Die MATH-Value-Berechnung ist durchgängig
korrekt — belegt auch für nicht-Affine-Suiten: `Sqrt` (Value-Case `floor
result` PASS, nur `cyc[0..2]` als Timing-Pins fail) und `Div` (Value-Cases 0–12
PASS, alle 4 Fails = `cyc[0..3]`-Timing-Pins, z. B. cyc[0] 250 vs Pin 270).

## 6. Next Steps (priorisiert)

1. ~~**ObjAffineSet `--bios` Zero-Output**~~ — **ENTFÄLLEN (siehe §5.2-Korrektur):
   kein Value-Bug.** Verifiziert 25/26 in beiden Modi, alle Value-Cases korrekt
   (`exp == meas`); es bleibt nur der `cyc`-Timing-Pin (§5.1). Nicht als
   Value-Bug weiterverfolgen.
2. **`--bios` Timing-Abgleich**: gemessene `cyc` vs. Pins (−3…−36, nicht
   konstant) — Harness-Overhead bzw. Zyklus-Abgleich der Shift-Loop prüfen.
   Mittlere Priorität (Accuracy, keine Value-Korrektheit).
3. **Native Timing-Pins**: dokumentierte Limitation; optional Cycle-Padding
   (falsche Accuracy + Perf-Kosten — nicht empfohlen). Niedrige Priorität.
4. **Zelda weiß** (praexistente Lücke): **triagiert — siehe §8.** BIOS-Bootlogo
   rendert korrekt bis ~Frame 260, dann Display aus (`DISPCNT=0`) + rein weiß;
   BIOS-less-Pfad identisch weiß. Root-Ursache (Spiel-Rendering/Handoff nach dem
   Logo) bleibt ein separater Accuracy-Strang — Diagnose-Werkzeug `zeldadisp` liegt bei.

## 7. Beiliegende vorbestehende Änderung (in diesem Commit-Baum)

`cpu.rs` enthielt beim Arbeitsbeginn eine **uncommitted, bereits grüne** Änderung
aus dem Opcode-Test-Strang (HEAD `6d96478` „ARM/Thumb Luecken-Cases"):
Register-Offset-Single-Transfer mit Writeback (`str r0, [r6, r5, lsl #2]!`,
Bit 21) schrieb previously nicht `Rn` zurück — causa der SWITESTS-State-
Corruption. Fix + 4-Golden-Test `arm_single_transfer_register_offset_writeback`
(Gold: mGBA `decoder-arm.c` Block -7A-/-78-/-7B-/-72-). Diese Änderung ist
**eigenständig** (nicht Teil der MATH-Fixes) und wurde separat committet;
Suite bleibt 217/217 grün.

## 8. P4-Triage: „Zelda Minish Cap weiß" (Schritt 4 — untersucht)

### 8.1 Methode
Neuer Diagnose-Probe `crates/gba-core/examples/zeldadisp.rs`
(`zeldadisp <rom> <bios> [frames]`): bootet `--bios`, läuft N Frames und dumppt
`DISPCNT`/`BG0–3CNT` + affine BG2-Register + Palette[0..16] + Framebuffer-Statistik.
Flankierend Frame-Scan via `gba-cli --rom … --bios … --frames N --png …`.

### 8.2 Befund (Zelda Minish Cap USA, 16 MiB, `GBAZELDA MC`/`BZME`)
| Frames | PNG | DISPCNT | Inhalt |
|---|---|---|---|
| 0 – 260 | 4080 B | `0x0100` | **emibios-BIOS-Bootlogo rendert korrekt** („emibios" + Cart-Title/Code) |
| 280 – 600 | 1197 B | `0x0000` | Framebuffer rein weiß (38400×`0x7FFF`), Palette nur Einträge [0..1]=weiß, Rest 0 |

- Der **BIOS-Bootlogo wird korrekt gerendert** (sichtbar bis ~Frame 260).
- Danach schaltet das Display ab (`DISPCNT=0`) und der Framebuffer wird weiß —
  **Zeldas Titel-Screen rendert nie.** Palette bleibt (nahezu) leer → das Spiel
  hat den Titel-Screen-Aufbau (Palette/BG) unter `--bios` bis Frame 600 nicht
  erreicht.
- **BIOS-less-Pfad identisch weiß** (300f u. 600f je 1197 B) → die Lücke ist
  generisch für Zelda, **nicht** an den BIOS-Logo-Handoff gebunden.
- CPU läuft in beiden Pfaden sauber: `exit 0`, **168 538 796 Zyklen** bei 600f
  (= 600×280 896 + Tail), **kein Hänger/Crash** → reines Rendering-/Boot-Lücke.
- Referenz: **mGBA bootet dasselbe ROM bis zum Titel** (verifiziert, s.
  `mgba-probe`). Damit divergiert gta-rust im Zelda-Boot-Pfad.

### 8.3 Einordnung
- **Präexistent** (A/B gegen `a2ba13d` identisch weiß) — **nicht** durch die
  MATH-Fixes (Fix A Carry-Routing / Fix B Zero-Div) verursacht.
- Eingegrenzt auf den Pfad **nach dem BIOS-Logo bzw. beim initialen
  Display-Enable** von Zelda. Ob BIOS→Spiel-Handoff, ein vom Spiel erwarteter
  IRQ/DMA/Timer, oder das initiale BG/Palette-Setup die Ursache ist, ist **nicht
  verifiziert** und gehört in den separaten Strang.

### 8.4 Fortschritt-Schritt (P4)
MMIO-/Instruktions-Trace ab Frame ~250 (Logo→Weiß-Übergang) **gegen einen
mGBA-Diff** fahren: bei welchem PC/welchem Register bleibt `DISPCNT=0`?
Werkzeuge: `zeldadisp` (Register/Palette/FB-Dump) + `gba-cli --trace` +
Frame-Scan. Bis dahin bleibt „Zelda weiß" als dokumentierte, triagierte Lücke
stehen (kein Blocker für die MATH-Fixes).
