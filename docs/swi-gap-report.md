# SWI-Abdeckung: ROM `test_rom.gba` (SWITESTS / SWIT01) vs. gta-rust

Stand: 2026-12-13. Die §1-Tabelle ist ein Snapshot eines frueheren HEAD;
der aktuelle Implementierungsstand steht in der Git-Historie und in
`docs/COVERAGE.md`. Siehe §6 fuer die `--bios`-Paritaets-Arbeit dieses Chats.
ROM: 1 048 576 B, md5 `5127b0d7ede7f41de485ddc6d80b6f6d`, Titel „SWITESTS".
Boot: ✅ animiertes emibios-Logo + Handoff an ROM-Code (Frame 250 PNG verifiziert);
Frames 300–600: einfarbiger Screen → ROM-Test-Logik läuft, menü-getrieben.

## 1. Was die ROM testet (Call-Site-Scan + offizielle BIOS-Tabelle)

Der ROM ruft **genau** diese SWIs auf (Scan: 21 Services, 55 Call-Sites):

| SWI | Dienst | ROM-Call-Sites | gta-rust (nativ) | Status |
|-----|--------|---------------|------------------|--------|
| 0x06 | Div | 3 | `cpu.rs svc_div` | ✅ **implementiert + 2 Gates**: `swi_div_cpu.rs` (21 Cases) + `swi_rom_vectors.rs` (**346 ROM-Vektoren**, siehe §5) |
| 0x07 | DivArm | 1 | — | ❌ offen |
| 0x08 | Sqrt | 1 | — | ❌ offen |
| 0x09 | ArcTan | 1 | — | ❌ offen |
| 0x0A | ArcTan2 | 1 | — | ❌ offen |
| 0x0B | CpuSet | 4 | `swi.rs svc_cpu_set` | ✅ **implementiert**: `swi_mem_cpu.rs` (14 Tests) |
| 0x0C | CpuFastSet | 3 | `swi.rs svc_cpu_fast_set` | ✅ **implementiert**: `swi_mem_cpu.rs` |
| 0x0D | GetBiosChecksum | 1 | `swi.rs svc_get_bios_checksum` | ✅ **implementiert**: `swi_mem_cpu.rs` |
| 0x0E | BgAffineSet | 2 | — | ❌ offen |
| 0x0F | ObjAffineSet | 2 | — | ❌ offen |
| 0x10 | BitUnPack | 9 | — | ❌ offen |
| 0x11 | LZ77UnCompWram | 3 | `swi.rs svc_lz77_uncomp_wram` | ✅ **implementiert**: `swi_lz77_cpu.rs` (6 Tests) |
| 0x12 | LZ77UnCompVram | 5 | `swi.rs svc_lz77_uncomp_vram` | ✅ **implementiert**: `swi_lz77_cpu.rs` |
| 0x13 | HuffUnComp | 3 | — | ❌ offen |
| 0x14 | RLUnCompWram | 3 | `swi.rs svc_rl_uncomp_wram` | ✅ **implementiert**: `swi_rl_cpu.rs` (5 Tests) |
| 0x15 | RLUnCompVram | 3 | `swi.rs svc_rl_uncomp_vram` | ✅ **implementiert**: `swi_rl_cpu.rs` |
| 0x16 | Diff8bitUnFilterWram | 3 | `swi.rs svc_diff8_wram` | ✅ **implementiert**: `swi_diff_cpu.rs` (5 Tests) |
| 0x17 | Diff8bitUnFilterVram | 3 | `swi.rs svc_diff8_vram` | ✅ **implementiert**: `swi_diff_cpu.rs` |
| 0x18 | Diff16bitUnFilter | 3 | `swi.rs svc_diff16` | ✅ **implementiert**: `swi_diff_cpu.rs` |
| 0x19 | SoundBias | 1 | — | ❌ offen |
| 0x1F | MidiKey2Freq | 1 | — | ❌ offen |

Kein SWI ≥ 0x2B (Tabelle endet bei 0x2A). Der ROM-Menu-Text „Arc" = ArcTan(2) ✓.

## 2. Verifikations-Belege aus diesem Lauf

1. **ROM vs. echtes emibios** (`gba-cli --bios gba_bios.bin`, Frames 250/300/450/600):
   Boot-Screen + Handoff identisch; Frames 300–600 einfarbig (md5
   `e23294c6b10ba94f3f10e9f3d54c4a3e`) → ROM-Testcode läuft, aber die SWI-
   test-Menü-Ausgabe braucht Interaktion/andere Frames.
2. **Div-Parität**: ROM-Ergebnisse für positive Divisionen = echtes BIOS =
   our `svc_div`. Negative Division: BIOS/Emulator truncieren gegen Null
   (`(100,-7) → q=-14, r=+2`). Die anfänglich falschen Floor-Erwartungen
   (`q=-15`) standen in unserer eigenen `divcheck.gba`-Tabelle und wurden
   korrigiert — die SWITESTS-ROM selbst erwartet **Trunkierung** (bewiesen
   durch den Runtime-Capture, §5: 349/349 gemessene Paare = Trunkierung,
   0 Abweichungen).
3. **Div-by-0**: echtes BIOS hängt; unser Shim lässt Register unverändert
   (dokumentierter Verzicht).

## 3. Implementierungs-Backlog (Priorität)

Reihenfolge nach ROM-Call-Frequenz + Schwierigkeit:

1. **CpuSet / CpuFastSet** (0x0B/0x0C, 7 Sites) — trivial, Word-Copy/Fill.
2. **GetBiosChecksum** (0x0D) — trivial, Konstante.
3. **RLUnComp / LZ77UnComp / HuffUnComp / BitUnPack** (0x10–0x15, 26 Sites) —
   Dekompressions-Familie, mittlerer Aufwand, gemeinsame Ring-Pipeline.
4. **Diff-Filter** (0x16–0x18, 9 Sites) — einfach (Differenz-Rückwärtsfilter).
5. **Sqrt / DivArm / ArcTan / ArcTan2** (0x07–0x0A) — numerische Routinen;
   Referenz: gba_bios.bin disassembliert (Entry-Adressen in §1-Tabelle oben).
6. **BgAffineSet / ObjAffineSet** (0x0E/0x0F) — Matrix-Param-Generatoren.
7. **SoundBias / MidiKey2Freq** (0x19/0x1F) — APU-nah.

Jeder neue SWI bekommt einen CPU-Level-Paritätstest (Muster: `swi_div_cpu.rs`:
Case-Tabelle → `Cpu::svc_xxx()` → erwartete Register, inkl. Edge-Cases
i32::MIN, b==0, Overflow-Wrap) **plus** einen ROM-End-to-End-Lauf gegen echtes
BIOS als Gegenprobe.

## 4. Eigene Suite-ROMs (neu, this chat)

- `gba-tests/tests/swi_div_cpu.rs` — 21-Case CPU-Paritätsgate für SWI 0x06
  (inkl. MAX32/-1-Fall-Bonus: q=0x80000001, r=0).
- `gba-tests/tests/swi_suite.rs` — End-to-End: `divcheck.gba` (selbst gebaut,
  21 Cases, ROM-seitige Erwartungstabelle) bootet via `gba-cli` und stimmt mit
  der ROM-Erwartung überein, solange Semantik = echtes BIOS.
- Generator: `tools/gen_swi_suite.py` (generiert `divcheck.gba`: ARM-Stub +
  Result-Screen) — Vorlage für künftige SWI-Suite-ROMs.
- Volle Suite: **90/90 grün** (`cargo test --release --workspace`).

## 5. Runtime-Extraktion: die ROM-Tests als Prozessor-Tests (neu)

Die SWITESTS-ROM verifiziert Div **nicht** gegen eingebettete Erwartungs-
tabellen, sondern gegen ihre eigene Software-Referenz-Division (`bl #0x250`).
Die Testvektoren wurden deshalb **zur Laufzeit** extrahiert:

- **Probe**: `gba-core/examples/romvec_capture.rs` — bootet die ROM, hängt
  einen Instruction-Trace-Hook an den gemeinsamen Div-Runner (0x08001428):
  Hook @ `0x080014a0` (post-`ldm`) liefert die Inputs `a, b`; Hook @
  `0x080014b4` (post-`svc`) das gemessene `q, r`.
- **Tool**: `tools/extract_rom_vectors.py` — parst den Capture, dedupliziert,
  emittiert Rust-Tabelle + JSON. Reproduzierbar: `cargo build --example
  romvec_capture` → `romvec_capture switests.gba 900 > capture.txt` → Tool.
- **Ergebnis**: **346 eindeutige (a, b)-Vektoren** aus dem ROM-Kreuzprodukt
  (19 Dividenden × 20 Divisoren, vom ROM-Loop selektiv übersprungen:
  346 von ≤380 Paaren). Dividenden: {0, ±1, ±2, ±7, ±10, ±100, 0xFFFF,
  0x10000, 0x12345, -0x12345, 0x40000000, 0x7FFFFFFF, i32::MIN,
  -0x7FFFFFFF}; Divisoren: dieselbe Menge **plus** {0, 0x3039 (12345 dez)}.
  Enthalten sind außerdem der Overflow-Subtest (i32::MIN / -1 →
  0x80000000-Wrap) und der Zero-Subtest (b = 0 → Register unverändert).
- **Gate**: `gba-tests/tests/swi_rom_vectors.rs` — füttert jeden Vektor
  direkt in `Cpu::svc_div()`; Erwartungswerte **unabhängig** aus Rust-nativer
  i32-Arithmetik (Trunkierung gegen Null, Rest vom Dividenden-Vorzeichen;
  b=0 → Register unverändert; MIN/-1 → 0x80000000-Wrap). Nicht zirkulär.
- **Mutationsschutz verifiziert**: q/r in `svc_div` vertauscht → **319/346
  Vektoren schlagen fehl**; restauriert → 2/2 grün.
- completeness-Guard pinnt die Sonderfälle (MIN/-1, 0/0, -1/0, MAX32/-1,
  0x12345/0x12345) gegen versehentliches Trimmen der Tabelle.


## 6. BIOS-Paritaet `--bios`: Division-Park behoben (neu, this chat)

Die SWITESTS-ROM wurde gegen das **echte emibios-BIOS** (`gba-cli --bios
gba_bios.bin`) verifiziert — nicht nur gegen unsere nativen Services.

### 6.1 Doppelausführung von SWIs unter `--bios` (commit `22df1fb`)
Vor dem Fix wurde bei einem `swi` **immer** der native Dienst (`svc_call`)
ausgefuehrt — auch wenn das echte BIOS geladen war. Danach sprang die CPU zum
emibios-Handler (Vektor `0x08`), der die Register r0–r3 bereits korrupt
vorfand. Fix: `svc_call` nur noch bei `!bus.has_bios()` (neu
`MemBus::has_bios`, Default `false`). Suite blieb gruenn.

### 6.2 Division-Park: `asr #32` wurde als No-Op decodiert (dieser Chat)
**Symptom:** Der `--bios`-Boot der ROM fror ein — die CPU parkte dauerhaft bei
`0x1068: b .` (= emibios `.div_freeze`), Framebuffer blieb hängen.

**Ursache:** emibios berechnet `|Number|` im Divide-by-Zero-Pfad ueber das
Sign-Mask-Idiom `mov r12, r0, asr #32` (Wort `0xe1a0c040`). Laut ARM
`DecodeImmShift` (DDI0406C A8.4.3) kodiert `imm5 == 0` fuer **LSR und ASR eine
Shift-Breite von 32**; nur LSL interpretiert 0 als „keine Verschiebung".
Unser `operand2` bildet `imm5 == 0` aber uniform auf „no shift" ab, sodass
`asr #32` r12 = Number (statt der Sign-Maske) ergab. Das-verfaelschte
`|Number|`: Faelle mit `|Number| <= 1` (die laut emibios sauber zurueckkehren)
wurden faelschlich als `|Number| >= 2` gewertet und liefen in `.div_freeze`.

**Fix:** `crates/gba-core/src/cpu.rs` `operand2` — der Immediate-Pfad bildet
`imm5 == 0` + Typ LSR/ASR auf Shift-by-32 ab (analog zum `a >= 32`-Zweig von
`barrel_shift`). LSL #0 bleibt No-Op (carry erhalten).

**Regression-Gate:** `cpu::tests::operand2_imm5_zero_is_shift_by_32` —
mutationssicher (positiver ASR-Fall + LSR-Fall unterscheiden den Fix vom No-Op-
Bug; der emibios-Fall war `Div(Number>0, 0)`).

**Verifikation** (`--bios`, 600 Frames = 168 537 600 Zyklen, Exit 0): Die ROM
bootet bis ins Test-Menü und `runAll()` schließt ab (Summary-Magic `UIOK`
gelatcht bei Frame 314) — kein Freeze/Park mehr. Verlässliche Ergebnis-Zähler
stehen in §6.3 (State-Read); der On-Screen-Menu-Text ist ein Render-Artefakt.
Reproduktion: `gba-cli --rom test_rom.gba --bios gba_bios.bin --frames 600`.

### 6.3 Suite-Parität: nativ vs. echtes BIOS (aufgeklärt)

Der zuvor angenommene Gap („17 vs. 28 Fälle pro Suite", „544 vs. 665") war
**teilweise** ein Darstellungs-Artefakt: `State`/Summary-Reads sind verlässlich
(Σn = 544). **Korrektur (siehe §6.5):** Das Menü ist *nicht* pauschal ein
Artefakt — im nativen Pfad rendert es `108/544` und stimmt mit dem `State`
überein; nur im `--bios`-Pfad weicht das Menü (`231/665`) vom `State`
(`110/544`) ab.
Ein direkter `State`/Summary-Read — das neue Diagnose-Tool
`crates/gba-core/examples/swisuite.rs` (parst EWRAM `State` @0x02000000 +
Summary @0x02026800, abgeglichen gegen das ROM-eigene `UIOK`-Summary-Wort) —
liefert die verlässlichen Zahlen:

| Pfad | Frames bis `runAll` fertig | Summary (pass/total) |
|------|---------------------------|----------------------|
| nativ (ohne BIOS) | 42 | **108/544** |
| `--bios` (emibios) | 314 | **110/544** |

Beide Pfade laufen **dieselben 32 Suiten** mit **dieselben Fall-Zahlen pro
Suite** (Σn = 544, `n_cases` = 531). Die Pass-Zahlen pro Suite sind bei
**29 von 32 Suiten identisch**; nur 3 MATH-Suiten weichen ab:

| Suite (Typ) | nativ | `--bios` | Δ |
|-------------|-------|----------|---|
| BitUnPack (MATH) | 0/26 | 6/26 | BIOS +6 |
| Arc (MATH) | 6/17 | 4/17 | nativ +2 |
| Cpu (MATH) | 6/17 | 4/17 | nativ +2 |

**Befunde:**
- Der native SWI-Bridge ist für dieses ROM **verhaltensmäßig nahezu identisch**
  zum echten emibios-BIOS (29/32 Suiten exakt gleich) — starker Paritäts-Beleg.
  Der `svc_call`-Dispatch von HEAD deckt alle 21 SWIs des ROM-Scans ab
  (0x06–0x1F); die „❌ offen"-Markierungen in §1 sind veraltet (siehe
  Header-Hinweis + `docs/COVERAGE.md`).
- Die geringe Gesamtpass-Rate (108–110/544) wird von den **14 REGIONS-Suiten
  (323 Fälle, in beiden Pfaden 0)** dominiert: Das sind Zyklus-Genauigkeits-
  Goldens (`GOLDEN_CYC`), die nicht zu unserem Zyklus-Modell passen — ein
  Zyklus-Präzisions-Problem, kein SWI-Problem.
- Die 3 abweichenden Suiten sind **Follow-up-Recherche** (nativ vs. emibios
  Verhaltens-Äquivalenz; noch kein verifizierter Root-Cause). Dass nativ bei
  Arc/Cpu *mehr* passt als das echte BIOS, legt nahe, dass die ROM-Erwartungen
  dort tolerant/bereichs-basiert sind statt strikte emibios-Ausgabe — oder
  ROM↔BIOS weichen in der Revision ab.

Reproduktion: `swisuite test_rom.gba` (nativ) bzw.
`swisuite test_rom.gba --bios emibios_gba_bios.bin`.

### 6.4 Test-Infra: `cart_save_media_parity` Stack-Overflow (dieser Chat)
Beim Suite-Lauf ueberlief `cart_save_media_parity` den Test-Thread-Stack: auf
`*-unknown-linux-musl` haben spawned Threads eine kleine Default-Stack, auf die
das ~554-KB-`Machine` nicht passt. **Vorbestehend** (reproduziert auch mit
zurueckgesetztem operand2-Fix — kein Impact dieses Chats). Fix: Body in einen
64-MB-Stack-Thread gepackt (Pattern wie `cart_persistence`). Suite danach
**165/165 gruen** (`cargo test --workspace`).

### 6.5 Menü-vs-State-inkonsistenz im `--bios`-Pfad (dieser Chat)

Eine frühere Fassung von §6.3 erklärte das ROM-On-Screen-Menü pauschal als
„Render-Artefakt" mit „Platzhalter-Werten". **Das ist so nicht korrekt.** Eine
VRAM-Dump-Untersuchung (desselbe `swisuite --dumpmem`, VRAM @ `0x6000000` =
Datei-Offset `32768+262144`) zeigt:

| Pfad | Menü-Titel (VRAM) | EWRAM-`State` | konsistent? |
|------|-------------------|---------------|-------------|
| nativ | **108/544** | 108/544 | **ja** |
| `--bios` | **231/665** | 110/544 | **nein** |

- **Nativ** rendert das Menü `108/544` und die Suitenzeilen `06/17` — exakt
  konsistent mit dem gelesenen `State`/Summary. Das native Menü ist damit
  **verlässlich**, kein Artefakt.
- **`--bios`** rendert `231/665`, während derselbe Lauf `State` = `110/544`
  meldet. Menü und `State` widersprechen sich im BIOS-Pfad.

Weitere Beobachtungen:
- Das `cases[]`-Array (einzelne Testfall-Records) ist in **beiden** Pfaden fast
  leer (`pass` = 0 für alle, nur `case[0]` „division" benannt), obwohl
  `tests[].pass` auf 110 (bzw. Menü 231) summiert.
- Die im ROM-Binär vorkommenden Suiten-/Fall-Namen passen **nicht** zum
  verfügbaren emibios-Quellbaum (`switest.zig`, `suite_defs.zig`) — die
  `test_rom.gba` wurde aus **anderer/älterer** Quellversion gebaut. Menü- und
  `State`-Logik lassen sich deshalb nicht abschließend gegeneinander prüfen.

**Folge:** Die in §6.3 aufgestellten „3 MATH-Suiten-Unterschiede (108 vs 110)"
basieren auf den `State`-Reads und sind als solche korrekt — aber das BIOS-Menü
(`231/665`) ist **intern inkonsistent** zum BIOS-`State` (`110/544`). Der
wahre BIOS-Pfad-Endwert ist damit **nicht abschließend geklärt**; eine Klärung
erfordert den passenden ROM-Quellstand oder einen Referenz-GBA-Emulator
(Zyklus-Parität). Der native Pfad ist in seinem Reporting **selbst-konsistent**.

Reproduktion: `swisuite test_rom.gba --bios emibios_gba_bios.bin --dumpmem x.bin`
(VRAM @ Datei-Offset `32768+262144` dekodieren) gegen den `State`-Read.
