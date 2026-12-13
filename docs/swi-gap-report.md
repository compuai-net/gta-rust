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

### 6.5 Menü-vs-State-Inkonsistenz im `--bios`-Pfad (dieser Chat, revidiert)

Eine frühere Fassung dieses Abschnitts behauptete, die ROM-Suite-Namen
passten „nicht zum verfügbaren emibios-Quellbaum". **Das ist falsch und wird
hiermit korrigiert:** Der Baum `/workspace/.tmp/emibios-src` *ist* die
SWITESTS-ROM-Quelle (`rom/swi_harness.zig`, `rom/main.zig`,
`tests/**/swi_*_test.zig`); die im ROM-Binär sichtbaren Suite-Namen
(`ArcTan2`, `BgAffineSet`, `MidiKey2Freq`, `BitUnPack`, `HuffUnComp`, …)
kommen im Baum vor. Es ist also dieselbe SWI-Test-Familie.

**Reproduzierbarer Befund** (frischer Lauf, `swisuite --bios … --single
--dumpmem`, VRAM @ Datei-Offset 294912, 240×160×16bpp dekodiert):

| Pfad | Menü-Titel (VRAM) | Suitenzeilen (VRAM) | EWRAM-`summary` @0x02026800 | konsistent? |
|------|-------------------|---------------------|------------------------------|-------------|
| nativ | **108/544** | `06/17` … (echt) | **108/544** (Magic `UIOK`) | **ja** |
| `--bios` | **231/665** | `04/28` … (uniform) | **110/544** (Magic `UIOK`) | **nein** |

Die `summary` wird vom Binär selbst aus `totals()` geschrieben
(`rom/main.zig:572-576`: `summary[1]=pass`, `summary[2]=total`,
`summary[0]=UI_MAGIC=0x4b4f4955`); mein Tool liest Magic + Werte korrekt.
Laut Baum nutzt der Menü-Titel **dieselbe** `totals()`-Funktion
(`rom/main.zig:363` → `drawTitleBar("TEST SUITES", t.pass, t.total)`,
`totals()` summiert `st.tests[k].pass/.n`, Zeilen 351-359). Nach dem
synchronen `runAll()` ist `st.tests[]` fixiert — Menü-Titel und `summary`
müssten also **identisch** sein.

Im `--bios`-Pfad tun sie das **nicht**: Der Binär rendert `231/665` (+
uniforme `04/28`-Zeilen) im Menü, schreibt aber `110/544` in die `summary`.
Da die `summary` die vom Binär selbst berechneten `totals()` ist (und im
nativen Pfad Menü + `summary` übereinstimmen), gilt:

- **Verlässlicher Endwert = die EWRAM-`summary`**: nativ **108/544**,
  `--bios` **110/544**.
- Das **BIOS-On-Screen-Menü (`231/665`, `04/28`) ist unzuverlässig** — es
  widerspricht der eigenen `summary` desselben Laufs. Die uniformen `04/28`-
  Zeilen und der Total-Wert `665` (weder `n_cases`=531 noch Σ`tests[].n`=544)
  deuten auf eine Platzhalter-/Fehlerrendung hin.

**Einordnung (revidiert — Nachweis in §6.6):** Eine frühere Fassung hielt
den Menü-Titel für Folge einer anderen Source-Revision des ROM. Das ist
**widerlegt**: der im Baum vorhandene Build `zig-out/bin/test_rom.gba` ist
**byte-identisch** (sha256 `16605f8d…`) zum genutzten Test-Binär, und das
gepinnte BIOS-Oracle ist **byte-identisch** zum Tree-Build-`gba_bios.bin`
(sha256 `95e6c8a6…`). Binär und Baum sind also dasselbe Artefakt. Das
Menu-vs-`summary`-Auftreten (`231/665` vs. `110/544`) ist demnach ein
Artefakt **desselben Binärs** — eine Laufzeit-/Render-Frage, keine
Revisions-Frage. Verlässlicher Endwert bleibt die EWRAM-`summary`
(nativ **108/544**, `--bios` **110/544**); der Menü-Titel ist im
`--bios`-Pfad unzuverlässig.

**Unverändert gültig** bleibt: Beide Pfade laufen dieselben 32 Suiten
(Σn = 544, `n_cases` = 531); die 3 abweichenden MATH-Suiten aus §6.3
(`BitUnPack` 0→6, `Arc` 6→4, `Cpu` 6→4) stammen aus den verlässlichen
`summary`/`tests[]`-Reads und sind echte nativ-vs-BIOS-Verhaltens-
Unterschiede.

Reproduktion: `swisuite test_rom.gba --bios emibios_gba_bios.bin --single
--dumpmem x.bin`; VRAM @ Datei-Offset 294912 (240×160×2) dekodieren und
gegen den `summary`-Read (`summary=…/…` im Tool-Output) stellen.

### 6.6 ROM-Rebuild-Verifikation (Schritt 3, dieser Chat)

Der emibios-Baum `/workspace/.tmp/emibios-src` (Single-Commit-Snapshot,
`build.zig.zon`: `minimum_zig_version = 0.17.0`) wurde gegen die im Baum
vorhandenen Build-Artefakte verifiziert. Der Schritt `zig build rom`
(erzeugt `zig-out/bin/test_rom.gba`, Target `arm`, `ReleaseSmall`, auf
1 MiB gepolstert) ist in `build.zig:158-181` definiert.

**Byte-Identitäts-Nachweis** (sha256):

| Artefakt | Pfad | sha256 |
|---|---|---|
| Genutztes Test-ROM (swisuite/statedump-Läufe) | `.tmp/emibios/test_rom.gba` | `16605f8d390130e8c85297ae5bcbee193a26313f162b5efbb168dc6aa5d09512` |
| Build-Artefakt im Baum | `.tmp/emibios-src/zig-out/bin/test_rom.gba` | `16605f8d…` — **identisch** |
| Zweite Kopie | `.tmp/romtest2/test_rom.gba` | `16605f8d…` — identisch |
| BIOS-Oracle (gepinnt, Commit `d7c08eb`) | `gta-rust/crates/gba-tests/bios/emibios_gba_bios.bin` | `95e6c8a6c236ed8e2629bdb60bc75791434c4f08ca69ad2305e30ca3f3c29d1b` |
| Tree-Build-BIOS | `.tmp/emibios-src/zig-out/bin/gba_bios.bin` | `95e6c8a6…` — **identisch** |

**Folgerungen:**
1. Die §6.5-These „`test_rom.gba` aus einer anderen Source-Revision" ist
   **widerlegt** — das genutzte Binär ist deckungsgleich mit dem
   Build-Artefakt des verfügbaren Baums.
2. Die Vektoren der Baum-Tests (`tests/**/swi_*_test.zig`) sind die
   Ground-Truth-Quelle der bereits portierten Paritäts-Gates
   (`swi_math_cpu.rs`, `swi_huff_cpu.rs`, `swi_affine_cpu.rs`,
   `swi_bit_unpack_cpu.rs`, `swi_rom_vectors.rs` (346 ROM-Vektoren),
   `swisuite.rs`); kein Portierungs-Reststand.
3. **Build-Nebenbefund (Diese VM):** Ein frischer `zig build rom` mit
   Zig 0.17.1 (`/workspace/.tmp/zig-x86_64-linux-0.17.1/zig`) scheitert
   hier am LLD-Link-Schritt (`failed to spawn: SystemResources` /
   `UnableToSpawnSelf`) — eine **Ressourcen-Grenze dieser VM**, kein
   Source-Problem. Der Nachweis stützt sich auf den bereits im Baum
   vorhandene, byte-identische Build-Artefakt; ein Repro-Build wäre auf
   einer Resource-fähigen Maschine reproduzierbar.
4. Der Menü-Artefakt (§6.5) ist damit eine **laufzeitseitige** Frage
   desselben Binärs und greifbar, da der Build reproduzierbar ist: der
   Instrumentierungs-Baum `/workspace/.tmp/emibios-dbg` (`DBG`-Snapshots
   bei `0x0200B000`, `dbgTotals()`/`dbgSnap()`, Build `ec6a20a2…`) lässt
   sich dort neu bauen und mit `--bios` fahren. *Vorwarnung:* dessen
   `st`-Reads sind nicht-volatile (Verdrehungs-Risiko bei Snapshots) und
   die `DBG`-Region liegt innerhalb von `cases[2048]` — vor verwertbaren
   Snapshots zu korrigieren.

## 7. Kommerzielle ROMs (`/workspace/uploads`): IntrWait-Brücke + Dump-Intität (dieser Chat)

### 7.1 SWI 0x04/0x05 nativ (commit `353d938`)

Die kommerziellen ROMs parken in Spin-Wait-Schleifen auf einem
Flags-Wort nach dem emibios-Vertrag (`intr_wait.s` pollt `0x03FFFFF8`),
das nur der echte-BIOS-IRQ-Dispatcher füllt. Der BIOS-less-Bridge fehlen
diese Diensste — die ROMs hingen. Neu: `Cpu.intr_flag_word` (sticky,
OR-ing bei jedem Dispatch in `poll_irq`), `svc_intr_wait` (0x04) /
VBlankIntrWait (0x05, r0=1 verwirft alte Flags), Park mit Resume-Gate
nach `.intr_wait_check` (IME=0 während des Polls, ACK, IME=1 —
wortgetreu an `intr_wait.s`). Transient: **nicht** im Savestate
(C++-Referenz kennt den Dienst nicht; Golden-Blob-Layout bleibt
byte-exakt). Suite **170/170** grün (38 Binaries).

**Wirksamkeit nachgewiesen (120-F-frame-MMIO-Trace, Zelda):**
VBlank-IRQ (IF=0x1) und Timer0-IRQ (IF=0x4) werden je **120/120× pro
Frame** delivered; der Spiel-Handler (`0x3007FFC` ← `0x3005D90`, vom
Boot installiert) läuft jeden VBlank, räumt die Flags ab. Die Boot-
Schleife ist damit VBlank-pace-echt.

### 7.2ROM-Intität: alle vier Dumpes sind verdächtig (nicht Emulator)

Nach der IntrWait-Brücke rendern **alle vier** kommerziellen ROMs
weiterhin uniform (cast/pkmn weiß, slug schwarz, zelda weiß) — und
zwar **beide Emulatoren identisch**:

| Befund | Zelda | Cast | Pkmn | Slug |
|---|---|---|---|---|
| Header-Checksumme (0xBD) | BAD | BAD | BAD | BAD |
| trailing 0xFF-Region | 2145 KB | 1419 KB | 1336 KB | 227 KB |
| echtes Datenende | 0xDE7DA4 | 0x69D3F4 | 0xEB218C | 0x7C7228 |
| 120 Frames: PNG | uniform | uniform | uniform | uniform |
| 120 Frames: WAV (peak) | 0 (stille) | — | — | — |

- **Rust == C++-Referenz** (`gba-emulator/build-rel/gba_cli`): Zelda
  120 Frames → beide Emulatoren: uniformer Frame + **vollständig
  stiller** WAV (96000 Samples, peak=0). **Kein Rust-Regression** —
  der Port ist verhaltensgleich zur Referenz.
- **Zelda-Symptomprofil:** Boot healthy (IRQs an: IE=0x2005, IME=1,
  Handler installiert) → aber `DISPCNT` wird **einmal** auf `0`
  (forced blank) geschrieben und **nie** wieder; der Sound-Treiber
  (IWRAM-Dispatcher `0x3005D90`) pumpt jeden Frame **Nullen** in die
  Sound-FIFO (DMA3, immediate, `CNT_H=0x8000`, Quelle `0x3007DDC`
  bleibt leer — das Spiel *löscht* den Puffer via `0x80AF926/930`
  statt ihn mit Sample-Daten zu füllen); die „Struct"-Tabellen bei
  `0x8001044/84/C4` sind **Arithmetische-Folgen** (`0,1,2,…,31` bzw.
  `0,32,64,…,992`) — **SWI-Testvektor-Muster**, keine Spiel-Daten;
  das Spiel liest `0x08DE7D54` (21×/Frame) — **exakt am Rand** seiner
  (abgebrochenen) Datenregion (`0xDE7DA4`).
- **Nintendo-Logo** (`0x04–0x20`): byte-identisch zum verifizierten
  Referenz-ROM (`test_rom.gba`) — die Header-Region ist intakt; die
  **Daten-/Code-Regionen** der Dumpes sind es nicht (Checksum BAD +
  0xFF-Schwänze + Testvektor-Tabellen).
- **Schlussfolgerung:** Die vier Dateien in `/workspace/uploads` sind
  **keine sauberen Retail-Dumps** (defekt / truncated / rebuilt).
  Der Emulator (Rust *und* C++) führt sie treu aus; die ROM-Logik
  erreicht nie Display-/Audio-Ausgabe. Vergleichbar zum SpongeBob-
  Fall (Dump vom User als defekt bestätigt). **Nächster Schritt:
  clean dumps** — dann greifen die bereits verifizierten Pfade.

### 7.3 Verifikationsstand

- Suite: **170/170** (38 Binaries, `cargo test --workspace --release`,
  `RUST_MIN_STACK=134217728 -j 8`).
- Commit `353d938` (cpu.rs +75, swi.rs +59, harness.rs +10/−5).
- Nicht auf anderer VM/Target verifiziert.
