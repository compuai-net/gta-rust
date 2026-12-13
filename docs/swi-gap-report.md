# SWI-Abdeckung: ROM `test_rom.gba` (SWITESTS / SWIT01) vs. gta-rust

Stand: 2026-12-13, HEAD `2392914` + Arbeitsstand dieses Chats.
ROM: 1 048 576 B, md5 `5127b0d7ede7f41de485ddc6d80b6f6d`, Titel „SWITESTS".
Boot: ✅ animiertes emibios-Logo + Handoff an ROM-Code (Frame 250 PNG verifiziert);
Frames 300–600: einfarbiger Screen → ROM-Test-Logik läuft, menü-getrieben.

## 1. Was die ROM testet (Call-Site-Scan + offizielle BIOS-Tabelle)

Der ROM ruft **genau** diese SWIs auf (Scan: 21 Services, 55 Call-Sites):

| SWI | Dienst | ROM-Call-Sites | gta-rust (nativ) | Status |
|-----|--------|---------------|------------------|--------|
| 0x06 | Div | 3 | `cpu.rs svc_div` | ✅ **implementiert + CPU-Test** (`swi_div_cpu.rs`, 21 Cases) |
| 0x07 | DivArm | 1 | — | ❌ offen |
| 0x08 | Sqrt | 1 | — | ❌ offen |
| 0x09 | ArcTan | 1 | — | ❌ offen |
| 0x0A | ArcTan2 | 1 | — | ❌ offen |
| 0x0B | CpuSet | 4 | — | ❌ offen |
| 0x0C | CpuFastSet | 3 | — | ❌ offen |
| 0x0D | GetBiosChecksum | 1 | — | ❌ offen |
| 0x0E | BgAffineSet | 2 | — | ❌ offen |
| 0x0F | ObjAffineSet | 2 | — | ❌ offen |
| 0x10 | BitUnPack | 9 | — | ❌ offen |
| 0x11 | LZ77UnCompWram | 3 | — | ❌ offen |
| 0x12 | LZ77UnCompVram | 5 | — | ❌ offen |
| 0x13 | HuffUnComp | 3 | — | ❌ offen |
| 0x14 | RLUnCompWram | 3 | — | ❌ offen |
| 0x15 | RLUnCompVram | 3 | — | ❌ offen |
| 0x16 | Diff8bitUnFilterWram | 3 | — | ❌ offen |
| 0x17 | Diff8bitUnFilterVram | 3 | — | ❌ offen |
| 0x18 | Diff16bitUnFilter | 3 | — | ❌ offen |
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
   (`(100,-7) → q=-14, r=+2`); das ROM „erwartet" in 5 Cases Floor-Semantik
   (`q=-15, r=+2`) → **ROM-Erwartung weicht vom echten BIOS ab** (dokumentiert
   in `swi_div_cpu.rs`).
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
