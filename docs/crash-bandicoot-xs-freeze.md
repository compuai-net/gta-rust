# Crash Bandicoot XS (ACQP) — Freeze-Analyse BIOS-less

> Stand: 2026-12-13, Live-Debug-Session. ROM: `/workspace/romrun/crash.gba`
> (8 MiB, Titel `CRASH`, Maker `AC`/ACTIVISION, gültiges GBA-Boot-Logo).
> Befund: Das Spiel bootet und rendert Intro/Credits, friert aber im
> BIOS-less-Pfad ein. Mit echtem emibios-BIOS (`--bios`) läuft es weiter.
> **Root Cause noch NICHT gefixt** — Diagnose steht, siehe §6/§7.

## 1. Symptom (verifiziert)

Frame-Progression (mean-Helligkeit des PNGs):

| Frames | BIOS-less (Shim) | `--bios` (emibios) |
|---|---|---|
| f30  | 0.073 | **0.787** (helles Intro) |
| f180 | 0.073 | 0.778 |
| f360 | 0.073 | 0.073 (Credits) |
| f600 | 0.073 | 0.071 |
| f900 | 0.073 | 0.031 (anim. V-V-Logo) |

- **BIOS-less:** `f30…f1800` byte-identisch (eingefroren auf dem
  Credits-Screen). Fein-Scan: Zustandsänderung endet bei ~Frame 3
  (Hash `b649ed1ac512`), danach Standbild für immer.
- **`--bios`:** progidiert echt weiter (Intro → Credits → animiertes
  „Vicarious Visions"-Logo).
- **START-Taste** (Input gespritzt): keine Wirkung → kein Eingabe-Warten.
- CPU spinnt **209 385×** bei `0x0000000C` (`b .` = Prefetch-Abort-Vektor,
  Shim-Trap). Erste *und letzte* Berührung, danach reiner Spin.

## 2. Kontrollfluss-Ursprung des Spins (trace-verifiziert)

Der Freeze ist eine **Kontrollfluss-Korruption**, kein Datenfehler:

1. Der **Spiel-IRQ-Handler** (`0x03000000`) ruft die Delay-Funktion
   (`0x08000720`) per `bx r0` auf. `bx r0` setzt `lr` **nicht** → die
   Delay-Func erbt `lr=0x150` vom Shim.
2. Die Delay-Func (`push {r4,r5}` … `pop {r4,r5}; pop {r0}; bx r0`) gibt
   nach `0x150` zurück — dem Shim-**IRQ-Epilog**
   (`0x150: pop {r0-r3,ip,lr}` / `0x154: subs pc, lr, #4`).
3. Wird der Epilog per **Branch** (nicht per IRQ-Eintritt bei `0x140`
   `push {…}`) erreicht, liegt nicht das bei `0x140` gespeicherte Stack-
   Layout auf dem Stack → ge-poptes `lr` wird zu **`0x0C`**.
4. `lr=0x0C` → `mov pc,lr` → `bx lr` → **`0x0C: b .`** = Endlosschleife.

### lr-Beweistabelle (8 Epilog-Durchläufe)

| Lauf | Zyklus | `lr` bei `0x154` | Ziel |
|---|---|---|---|
| 1 | 65 378 | `0x0802870a` | → Cart `0x08028706` ✅ |
| 2 | 197 263 | `0x080287da` | → Cart ✅ |
| 3–8 | 346 760 → 1 102 856 | **`0x0000000c`** | → `0x08` → … → **`0x0C`-Trap** ❌ |

Ab Lauf 3 kippt das ge-popte `lr` durchweg auf `0x0C`.

## 3. SWI-Audit (`GBA_SWI_DEBUG=1`, 40 Frames)

Crash ruft auf:

| SWI | Service (emibios) |次数 | gta-rust |
|---|---|---|---|
| `0x0B` | CpuSet | 8 | ✅ |
| `0x0C` | CpuFastSet | 3 | ✅ |
| `0x05` | VBlankIntrWait | 3 | ✅ |
| `0x12` | LZ77UnCompVram | 2 | ✅ |
| **`0x01`** | **RegisterRamReset** | 1 | ❌ **No-Op** (`svc_call _ => {}`) |

- `0x01` = `RegisterRamReset` laut emibios `swi_table.s`. In gta-rust ein
  stiller No-Op (r0 wird nicht gesetzt). **Aber:** boot-time-only, kaum
  die Freeze-Ursache (der Freeze sitzt im IRQ-/Epilog-Pfad, §2).
- Offene SWIs in gta-rust: `0x00` SoftReset, `0x01` RegisterRamReset,
  `0x02` Halt, `0x03` Stop. (`0x04`/`0x05` IntrWait/VBlankIntrWait sind
  implementiert.)

## 4. Ausgeschlossen / widerlegt

- **THUMB-PC-Quellen-Fix (WIP `cpu.rs`, §5): null Wirkung auf Crash.**
  Pre- und Post-Fix-PNGs sind **byte-identisch**. Die frühere
  „Interworking-Trampoline"-Diagnose greift für *dieses* Symptom nicht —
  der Trampoline-Pfad wird im Freeze-Zustand gar nicht mehr ausgeführt.
- **Kein Eingabe-Warten** (START ohne Wirkung).
- **Keine Datenkorruption** durch unimplementierte SWIs im Hotpath.

## 5. WIP (uncommittet): THUMB-PC-Quellen-Fix

`crates/gba-core/src/cpu.rs` (+107/−5, working tree):

- Thumb Data-Processing, die **PC (r15) als Quelle** lesen, sehen in
  Thumb-State architektonisch `addr+4`. Der Emulator hält `r[15]` in
  ARM-Konvention (`fetch+8`); der Fix rechnet über `pc_base = r[15]-4`
  um — für `MOV`/`ADD`/`CMP` (register). `BX`/`BLX`/`ADR`/Branches
  rechneten schon.
- Regressionstests: `thumb_data_proc_pc_source_addr_plus_4` (4 Goldens,
  inkl. exaktem Crash-Wort `0x467a` = `mov r2, pc`), plus
  `thumb_mov_pc`-Tests.
- **Status:** gba-core **12/12** grün, APU-Parität **23/23**. Volle
  Workspace-Suite diese Session **nicht** gefahren. **Null Wirkung** auf
  Crash (A/B, §4).
- **Entscheidung offen:** als Spec-Fix committen oder verwerfen.

## 6. Nächste Schritte (Vorschläge, unverifiziert)

- **A)** Stack-Korruption isolieren: Trace des Werts am Epilog-Stack über
  die Läufe 1→3, um den genauen Korruptionspunkt (wer schreibt das falsche
  `lr`) zu finden → dann chirurgischer Fix.
- **B)** Offene SWIs `0x00`–`0x03` (SoftReset/RegisterRamReset/Halt/Stop)
  nach emibios implementieren und A/B gegen Crash testen.

## 7. Ehrlicher Verifikations-Status

- **Verifiziert (Tool-Läufe dieser Session):** Frame-Progression-Tabelle,
  Spin-Zähler (209 385×), lr-Beweistabelle, SWI-Audit, A/B-PNG-Vergleich,
  gba-core-Tests.
- **Hypothese (noch nicht bewiesen):** der exakte Stack-Korruptions-
  mechanismus (Branch-vs-IRQ-Epilog-Besuch); der Präzise-Writer des
  falschen `lr` ist nicht isoliert.
- **Nicht verifiziert:** volle Workspace-Suite mit dem WIP-Fix; ob das
  Implementieren der offenen SWIs Crash heilt.

## 8. Reproduktion

```bash
export RUSTUP_HOME=/workspace/rust CARGO_HOME=/workspace/.cargo
export PATH=/workspace/rust/bin:$PATH
cd /workspace/gta-rust

# Build (ICE-Workaround: RUST_MIN_STACK + niedrige Parallelität)
RUST_MIN_STACK=134217728 cargo build --release -p gba-cli -j 2

# BIOS-less (friert ein)
./target/release/gba-cli --rom /workspace/romrun/crash.gba --frames 600

# Mit echtem emibios-BIOS (progidiert)
./target/release/gba-cli --rom /workspace/romrun/crash.gba \
    --bios crates/gba-tests/bios/emibios_gba_bios.bin --frames 900

# SWI-Audit
GBA_SWI_DEBUG=1 ./target/release/gba-cli --rom /workspace/romrun/crash.gba --frames 40

# Step-Debug (Hotspots/suspicious)
cargo run --release --example stepdbg -- /workspace/romrun/crash.gba
```

## 9. Debug-Tooling (ungetrackte Examples)

`castdbg.rs` (Ringpuffer-Transition-Catcher), `castprof.rs`,
`iwramwatch.rs`, `zeldafreeze.rs` — alle in
`crates/gba-core/examples/`, untracked (nur für diese Diagnose).
