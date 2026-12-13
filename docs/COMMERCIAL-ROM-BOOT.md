# Commercial-ROM-Boot-Status

> Aufgabe: die kommerziellen GBA-ROMs aus `/workspace/uploads/` sollen in
> gta-rust laufen (mindestens ein sichtbares, korrektes Spielbild). Diese Datei
> tracked die Analyse — **Schwerpunkt: Zelda: The Minish Cap** („erstmal zelda").

## ROM-Liste

| ROM | Datei | Titel / Code | Header-Checksum | BIOS-less | `--bios` |
|---|---|---|---|---|---|
| Zelda: The Minish Cap | `romrun/zelda.gba` | `GBAZELDA MC` / `BZME` | BAD | weiß | weiß |
| Castlevania: Harmony of Dissonance | (triagiert earlier) | — | — | — | — |
| Pokémon Feuerrot | (triagiert earlier) | — | — | — | — |
| Metal Slug Advance | (triagiert earlier) | — | — | — | — |

Alle vier ROMs booten ohne Crash; **keines** rendert Spiel-Content. Zelda ist der
aktuelle Fokus.

---

## Zelda: The Minish Cap — Diagnose (diese Session)

### Symptom
- **BIOS-less:** komplett **schwarzer** Screen — die CPU hing in einem
  Garbage-Decode-Loop (runaway stores).
- **`--bios` (emibios):** schwarz → **weiß**, aber kein Spielbild.

### Fix #1 (diese Session, verifiziert): THUMB `POP{PC}` muss Bit0 maskieren

**Bug:** Der THUMB-Epilog `pop {r4, pc}` (@0x8056086) schrieb den unmaskierten
`pc_val` nach `r[15]`. Laut ARMv7/GBATEK trägt eine Thumb-Return-Adresse in LR
**Bit0=1**; Thumb executiert nur an geraden Halfword-Adressen. Ohne Maske
landete der nächste Fetch auf einer **ungeraden** Adresse → misaligned garbage
decode → runaway stores → schwarzer Screen. `BX` und `MOV PC, Rm` maskierten
Bit0 bereits — `POP{PC}` nicht (Inkonsistenz).

**Fix** (`crates/gba-core/src/cpu.rs`, THUMB `POP{PC}`, ~Zeile 1357):
```rust
// vorher:  next = pc_val;
next = pc_val & !1u32;
```

**Verifikation (diese Session):**
- `golden_render` **7/7 pixel-exakt** (stärkstes CPU/PPU-Gate — keine
  Regression auf den Golden-ROMs).
- `gba-core` CPU-Unit-Tests **7/7** (inkl. `operand2_imm5_zero_is_shift_by_32`).
- THUMB-Tests: `cpu_thumb` 1/1, `thumb_imm_offsets` 6/6, `thumb_mov_pc` 5/5.
- **Zelda Live-Check:** schwarz → weiß (der Fix changed die CPU-Ausführung
  messbar; der ROM kommt weiter im Boot).

### Verbleibender Root-Cause: `VBlankIntrWait` (SWI 0x05) ist ein No-Op

Der ROM ruft `swi #5` (`VBlankIntrWait`) auf und pollt danach ein Flag in EWRAM
(`0x03005260`, Mirror von `0x02005260`). Das Flag wird vom **VBlank-Handler**
gesetzt — der aber **nie läuft**, weil:
1. der ROM beim Boot `IME=0` (und `IE=0`) setzt, und
2. `VBlankIntrWait` in der BIOS-less-Bridge (`svc_call`, SWI 0x05) ein **No-Op**
   ist — es enables neither IME noch wartet es auf VBlank.

Damit feuert kein VBlank-IRQ, der Handler läuft nie, das Flag bleibt 0 → der ROM
pollt Endlosschleife → weißer Screen.

**Ground Truth (emibios-Quelle):** `src/swi/power/intr_wait.s` —
`swi_VBlankIntrWait` = `IntrWait(r0=1, r1=1)`: stale VBlank-Flag verwerfen,
IME-Management, `HALTCNT`-Halt, auf das Flags-Wort `0x03FFFFF8` pollen (das der
emibios-IRQ-Handler setzt), bei matchendes Flag acknowledge + Return.

### Implementierungs-Plan (nächster Schritt — NICHT umgesetzt)

`VBlankIntrWait` (0x05) + `IntrWait` (0x04) faithful in der BIOS-less-Bridge:
1. **Stale-Flag-Discard:** IF-Bit0 löschen, damit auf ein *frisches* VBlank
   gewartet wird.
2. **IME-Enable** während des waits (damit ein etwaiger VBlank-Handler des ROMs
   feuern kann).
3. **Wait-Zustand:** dedizierter CPU-Wait (`wait_vblank`), der die Run-Loop
   line-weit (`+1232` Zyklen/Step) vorrücken lässt, bis das PPU-VBlank das
   Flags-Wort/IF setzt — **ohne** den IRQ-Exception-Pfad (der kehrt nicht sauber
   zum „after-SWI"-Zustand zurück).
4. **Wake:** Flags-Wort acknowledge, IME zurücket, Return an `addr+4`.

**Risiko/Aufwand:** intrikades Zusammenspiel aus SWI-Exception, Halt-Mechanismus,
IME und IRQ-Pfad. Muss mit voller Suite + SWITESTS-Parität + Zelda-Live gegen
Regressionen abgesichert werden. **Nicht in dieser Session umgesetzt** — der
Build-Environment (cgroup-Pids-Limit 256 → rustc-ICE bei LTO) macht einen
verlässlichen Voll-Suite-Lauf erschwert (siehe unten).

> **Ehrlichkeitshinweis:** Es ist **nicht verifiziert**, dass die
> VBlankIntrWait-Implementierung Zelda vollständig rendert. Mögliche weitere
> Gaps (z. B. Header-`checksum=BAD`, andere SWIs) bleiben offen.

---

## Build-Environment-Notiz (diese Session)

`cargo test --workspace --release` ICEte wiederholt (`rustc 1.100.1`,
`write.rs:1800`, leere query-stack). Root-Cause: **cgroup-Pids-Limit = 256**
(`pids.current` war ~234) — bei `-j 8` + `codegen-units=16` (bzw. dev-default
256) spawnnt rustc mehr Threads als das Limit erlaubt → `EAGAIN` → ICE.

**Workaround (verifiziert):** Dev-Profil (lto=false → kein LTO-ICE) +
`RUSTFLAGS="-C codegen-units=2"` + niedriges `-j`. Damit liefen
`golden_render` (7/7), `gba-core`-Unit-Tests (7/7) und die THUMB-Tests (12/12).
Der **volle** Workspace-Suite-Lauf war in dieser Session nicht durchführbar und
muss in einer cleanen Umgebung (ohne Pids-Cap) nachgezogen werden.
