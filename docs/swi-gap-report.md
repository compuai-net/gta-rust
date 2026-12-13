# SWI-Abdeckung: ROM `test_rom.gba` (SWITESTS / SWIT01) vs. gta-rust

Stand: 2026-12-13, HEAD `2392914` + Arbeitsstand dieses Chats.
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
