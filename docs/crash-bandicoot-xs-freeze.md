# Crash Bandicoot XS (ACQP) — Freeze-Analyse BIOS-less

> Stand: 2026-12-14, Live-Debug-Session (Fortsetzung). ROM:
> `/workspace/romrun/crash.gba` (8 MiB, Titel `CRASH`, Maker `AC`/ACTIVISION,
> gültiges GBA-Boot-Logo). Befund: Das Spiel bootet und rendert
> Intro/Credits, friert aber im BIOS-less-Pfad ein. Mit echtem
> emibios-BIOS (`--bios`) läuft es weiter.
>
> **Status 2026-12-14:** Root Cause **vollständig trace-verifiziert** (§2,
> §10). Offene SWIs `0x00`–`0x03` implementiert (Commit `576f16b`, Suite
> grün) — **hat den Freeze aber NICHT geheilt** (erwartungsgemäß: die
> Freeze-Ursache sitzt im IntrWait-Park/Wake-Pfad, nicht in diesen SWIs).
> **Der Freeze ist NICHT gefixt** — chirurgischer Fix-Kandidat in §10.2
> (Bank-Save/Restore), bewusst noch NICHT implementiert (Parity-Risiko).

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
- CPU spinnt bei `0x0000000C` (`b .` = Undef-Vektor-Spin, Shim-Trap).
  Erste *und letzte* Berührung, danach reiner Spin.

## 2. Root Cause — der Spin-Pfad (VOLLSTÄNDIG trace-verifiziert)

Der Freeze ist eine **Mode-/LR-Bank-Korruption** im IntrWait-Park/Wake-Pfad,
kein Datenfehler und (wie frühzeitig vermutet) **kein** Stack-Layout-Fehler.
Verifiziert mit `epilogtrace` (Ringpuffer um den ersten `PC=0x0C`-Hit) +
`GBA_IWAIT_DEBUG` + Diskassembly des Spiel-IRQ-Handlers (`0x03000000`) und
der ROM-BIOS-Stub-Tabelle (`0x0803a944…`).

**Exakte Instruktionskette (Zyklus 309 890 → 310 055):**

```
[310046] 0x08000750  bx r0          ; Delay-Func-Tail: r0=0x150 (Shim-Epilog,
                                     ;   geerbt via Shim 0x148 `add lr,pc,#0`)
[310047] 0x00000150  pop {r0-r3,ip,lr}   ; Shim-IRQ-Epilog
[310048] 0x00000154  subs pc, lr=0x0C, #4 → 0x08   ; + CPSR-Restore (SVC)
                                     ;   switch_mode(SVC) spart r14_bank[irq]=0x0C  ← KORRUPTION
[310049] 0x00000008  movs pc, lr_svc  ; Shim-SVC-Vektor: stellt Spiel-Mode (IRQ)
                                     ;   wieder her → lr = r14_bank[irq] = 0x0C
                                     ;   sp = sp_irq;  springt zu lr_svc = ROM-Stub
[310050] 0x0803a94e  bx lr           ; ROM-BIOS-Stub (`swi #0x0B; bx lr`), lr=0x0C
[310051] 0x0000000c  b .             ; → 0x0C: Endlosschleife (SPIN)
```

**Die Korruptionskette (5 Schritte):**

1. **Das Spiel ruft `IntrWait`/`VBlankIntrWait` aus IRQ-Mode auf** (seinem
   eigenen VBlank-Handler). Der SWI `switch_mode(SVC)` spart
   `r14_bank[irq]` = Return-Adresse des Callers und parkt den CPU
   (`halted=true`, `r[15]=0x10` = SVC-Shim). `lr_irq` bleibt intakt.
2. **VBlank-IRQ weckt den Park.** `poll_irq`: `enter_exception(0x18, IRQ,
   ret = r[15]-8+4 = 0x0C)` → **`lr_irq = 0x0C`** (die geparkte Shim-Adresse,
   ein Undef-/Trap-Vektor). `spsr_irq` = CPSR (SVC).
3. **Die Spiel-IRQ-Handler-Kette** (`0x03000000` → Tabellen-Dispatch →
   Sub-Handler → Delay-Func `0x08000720`) läuft und kehrt per
   `bx r0`→`0x150` (Shim-Epilog) zurück. Der Epilog `pop`s das bei
   `0x140` gespeicherte `lr_irq=0x0C`, dann `subs pc, 0x0C, #4 → 0x08`
   **+ CPSR-Restore (SVC)**. **Dieser `switch_mode(SVC)` spart das
   verseuchte `lr_irq=0x0C` in `r14_bank[irq]`** — hier entsteht die
   bleibende Korruption.
4. **Resume-Gate** (`intr_wait_check`, `cpu.rs`): `intr_wait_active &&
   !halted && r[15]==0x10` → matched → `r0`/`r3` gesetzt,
   `intr_wait_active=false`, Fall-Through.
5. **Shim-SVC-Vektor `0x08: movs pc, lr_svc`** stellt die Spiel-Ursprungs-
   mode (IRQ) aus `spsr_svc` wieder her → `switch_mode(IRQ)` lädt
   `lr = r14_bank[irq] = 0x0C` (verseucht aus Schritt 3) → Sprung zu
   `lr_svc` = ROM-BIOS-Stub. Der Stub `bx lr` (lr=0x0C) → **`0x0C: b .`
   = Spin.**

**Warum `--bios` (emibios) nicht friert:** Bei emibios läuft der Halt/Wake/
Check **inside emibios' Code** (`src/swi/power/intr_wait.s`): Der IRQ-Eintritt
landtet auf emibios' `exception_irq` (`src/irq_handler.s`), dessen Epilog das
**original** `lr_irq` (die unterbrochene Adresse *inside* `intr_wait.s`)
wiederherstellt und per `subs pc, lr, #4` zurück zu `.intr_wait_check`
springt — dort wird die Wait komplett und die ROM mit **korrektem `lr`**
(vermutlich aus dem `intr_wait`-Stackframe) verlassen. Der Shim-Pfad
verlässt die ROM dagegen über `movs pc, lr_svc` in eine Mode, deren
`lr`-Bank durch Schritt 3 korrupt ist.

## 3. SWI-Audit (`GBA_SWI_DEBUG=1`, 40 Frames)

Crash ruft auf:

| SWI | Service (emibios) | Anzahl | gta-rust (Stand 2026-12-14) |
|---|---|---|---|
| `0x0B` | CpuSet | 8 | ✅ |
| `0x0C` | CpuFastSet | 3 | ✅ |
| `0x05` | VBlankIntrWait | 3 | ✅ |
| `0x12` | LZ77UnCompVram | 2 | ✅ |
| `0x01` | RegisterRamReset | 1 | ✅ **implementiert** (`576f16b`) |
| `0x00`–`0x03` | SoftReset/RamReset/Halt/Stop | — | ✅ **implementiert** (`576f16b`) |

- **Update 2026-12-14:** Die vier offenen SWIs `0x00`–`0x03` sind jetzt
  nach emibios implementiert (Commit `576f16b`, Effect-Exakt-Ports aus
  `emibios-src/src/swi/**`). **A/B gegen Crash: keine Wirkung auf den
  Freeze** — erwartet, da die Freeze-Ursache im IntrWait-Park/Wake-Pfad
  sitzt (§2), nicht in diesen Services. Die Implementierung schließt
  trotzdem die Lücke aus `docs/swi-gap-report.md` und ist Suite-grün.

## 4. Ausgeschlossen / widerlegt

- **THUMB-PC-Quellen-Fix: verworfen.** Der frühere WIP (`cpu.rs`
  +107/−5) ist **nicht mehr im Working Tree** und wurde nicht committed.
  A/B (Pre-/Post-Fix-PNGs byte-identisch) hatte „null Wirkung" gezeigt;
  die Diagnose greift für dieses Symptom nicht. **Entschieden: verworfen.**
- **Kein Eingabe-Warten** (START ohne Wirkung).
- **Keine Datenkorruption** durch unimplementierte SWIs im Hotpath.
- **Kein Stack-Layout-Fehler** (frühere §2-Hypothese „Branch-vs-IRQ-Epilog
  → ge-poptes `lr`=0x0C"): **widerlegt.** Der Epilog-`pop` liefert korrekt
  das bei `0x140` gespeicherte `lr_irq` — das Problem ist nicht der Stack,
  sondern die **LR-Bank-Korruption** über `switch_mode` (§2 Schritt 3).

## 5. (entfällt — THUMB-PC-WIP verworfen, siehe §4)

## 6. Nächste Schritte

- ~~**A)** Stack-Korruption isolieren~~ → **ERLEDIGT (2026-12-14):**
  Korruptionspunkt isoliert = `switch_mode(SVC)` beim Epilog-CPSR-Restore
  spart das verseuchte `lr_irq=0x0C` in `r14_bank[irq]` (§2 Schritt 3).
- ~~**B)** Offene SWIs `0x00`–`0x03` implementieren + A/B~~ → **ERLEDIGT
  (2026-12-14, Commit `576f16b`):** implementiert, Suite grün, A/B = keine
  Freeze-Wirkung (erwartungsgemäß).
- **C)** Chirurgischer Fix für den IntrWait-Park/Wake-Bank-Leck (§10.2) —
  **offen**, Parity-Risiko, Verifikation nötig.

## 7. Ehrlicher Verifikations-Status

- **Verifiziert (Tool-Läufe, 2026-12-13/14):** Frame-Progression-Tabelle,
  Spin-Pfad (instruktengenau, `epilogtrace`-Ring 309 890→310 055),
  Diskassembly des Spiel-IRQ-Handlers + ROM-Stub-Tabelle, emibios-Ground-
  Truth (`intr_wait.s`, `irq_handler.s`), LR-Bank-Korruptionskette (§2),
  SWI-Audit, volle Workspace-Suite **grün** (nach `576f16b`).
- **Verifiziert (negative Ergebnisse):** SWI `0x00`–`0x03`-Implementierung
  heilt den Freeze NICHT (A/B); THUMB-PC-Fix hatte null Wirkung.
- **Hypothese (bewiesen für den Spin-Pfad, aber Fix nicht implementiert):**
  Der Bank-Save/Restore-Fix (§10.2) ist ein **Kandidat**, nicht verifiziert.
- **Nicht verifiziert:** ob der Fix (§10.2) den Freeze heilt, OHNE die
  `--bios`-Parität oder andere ROMs (Zelda, Pokémon, MetalSlug) zu brechen.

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

# IntrWait-Park/Wake-Trace (Root-Cause-Beweis, §2)
GBA_IWAIT_DEBUG=1 ./target/release/gba-cli --rom /workspace/romrun/crash.gba --frames 40 2>&1 | grep iwait | head

# Spin-Pfad-Ring (instruktengenau um den ersten PC=0x0C-Hit)
cargo run --release --example epilogtrace -- /workspace/romrun/crash.gba 1500000
```

## 9. Debug-Tooling (ungetrackte Examples)

`castdbg.rs` (Ringpuffer-Transition-Catcher), `castprof.rs`,
`iwramwatch.rs`, `zeldafreeze.rs`, `epilogtrace.rs` (Epilog-Besuche +
Ring um den ersten `PC=0x0C`), `epilogcpsr.rs`, `epilogwindow.rs` — alle in
`crates/gba-core/examples/`, untracked (nur für diese Diagnose).

## 10. Emibios-Ground-Truth + Fix-Kandidat

### 10.1 Wie emibios es richtig macht

**`src/swi/power/intr_wait.s`** (IntrWait/VBlankIntrWait): läuft als
gewöhnlicher Stack-Code — `stmfd sp!, {r4, lr}`, ackt alte Flags, IME=1,
`strb r3, [r12, REG_HALTCNT]` (**Halt inside emibios**), dann
`b .intr_wait_check`. Der Wake-IRQ landet auf emibios' `exception_irq`
(`src/irq_handler.s`):

```arm
exception_irq:
    stmfd sp!, {r0-r3, r12, lr}
    mov   r0, #MMIO_BASE
    add   lr, pc, #0        @ lr = 0x138 = DER EPILOG UNTERHALB
    ldr   pc, [r0, #-4]     @ → User-Handler an [0x03fffffc] (IWRAM-Mirror)
    ldmfd sp!, {r0-r3, r12, lr}   @ 0x138: Epilog — restores ORIGINAL lr_irq
    subs  pc, lr, #4               @ zurück zur unterbrochenen Instr (intr_wait_check)
```

Der User-Handler (Spiel) kehrt zu `lr=0x138` (emibios-Epilog) zurück; der
Epilog stellt das **original** `lr_irq` (= unterbrochene Adresse *inside*
`intr_wait.s`) wieder her und springt per `subs pc, lr, #4` zurück zu
`.intr_wait_check` — dort wird die Wait komplett und die ROM über
`ldmfd sp!, {r4, lr}; bx lr` mit **korrektem `lr`** verlassen.

**Kern-Unterschied zum Shim:** Bei emibios kehrt die Handler-Kette zum
emibios-Epilog zurück (→ `intr_wait_check` → ROM). Der Shim lässt die
Kette dagegen über `subs pc, lr_irq=0x0C → 0x08` (SVC-Vektor) direkt in
den `movs pc, lr_svc`-Mode-Restore laufen — und genau dieser Restore
exponiert die in Schritt §2.3 korruptierte `lr`-Bank.

### 10.2 Fix-Kandidat (NICHT implementiert — Parity-Risiko)

**Ziel:** Das Leck von `lr_irq=0x0C` in `r14_bank[irq]` verhindern, bzw.
das Original-`lr` wiederherstellen, bevor der Shim-SVC-Vektor die
Spiel-Mode wiederherstellt.

**Mechanismus (verifiziert):** `r14_bank[irq]` ist beim SWI-Eintritt intakt
(= Return-Adresse des Callers). Es wird bei §2 Schritt 3
(`switch_mode(SVC)` beim Epilog-CPSR-Restore) mit `0x0C` überschrieben.
Bei §2 Schritt 5 (Shim `movs` → `switch_mode(IRQ)`) wird das verseuchte
`0x0C` wieder geladen.

**Vorgeschlagener chirurgischer Fix:**
1. Neus CPU-Feld `intr_wait_saved_irq_lr: u32`.
2. In `svc_intr_wait` (SWI-Eintrug, SVC-Mode): `intr_wait_saved_irq_lr =
   r14_bank[IRQ]` speichern (das original `lr_irq` des Callers).
3. Im Resume-Gate (`intr_wait_check`, matched-Pfad), **vor** dem
   Fall-Through: `r14_bank[IRQ] = intr_wait_saved_irq_lr` restaurieren,
   damit der Shim-SVC-Vektor (`switch_mode(IRQ)`) das korrekte `lr` lädt.

**Offene Risiken (deshalb nicht blind implementiert):**
- Greift nur, wenn das Spiel `IntrWait` **aus IRQ-Mode** aufruft (der
  Freeze-Fall). Normale Aufrufe aus SYS/USR-Mode sind unaffected — aber
  der Save/Restore muss nested/mehrfach-aufgerufene IntrWait robust
  behandeln.
- Die Spiel-Handler-Kette läuft während des Wake-IRQ über den IRQ-Stack;
  muss sichergestellt werden, dass die Return-Adresse dort intakt bleibt.
- **Muss verifiziert werden:** Freeze weg (BIOS-less progidiert wie
  `--bios`) UND Suite grün UND `--bios`-Parität + andere ROMs
  (Zelda/Pokémon/MetalSlug) unversehrt.

**Alternative (sauberer, aber größer):** Den Shim-SVC-Vektor
(`0x08: movs pc, lr_svc`) für den IntrWait-Completion-Pfad umgehen und
die ROM emibios-style direkt aus dem Gate verlassen (ohne den
Mode-Restore, der die korrupte Bank exponiert). Höheres Parity-Risiko.
