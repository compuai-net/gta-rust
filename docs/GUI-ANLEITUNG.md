# gba-gui — eindeutige Build- & Startanleitung

> Warum dieses Dokument existiert: Ein Build **ohne** den DMA-Runaway-Guard
> (Commit `605cb79`) friert bei kommerziellen ROMs (Zelda Minish Cap,
> Castlevania: Harmony of Dissonance) ein — DMA wird mit `CNT_L=0` permanent
> re-armed, der Drain überläuft den Stack → GUI-Hang („not responding") bzw.
> SIGSEGV in der CLI (~Frame 277 / ~3 s). Zusätzlich wirkt ein **Debug-Build**
> (~1 Sekunde/Frame statt ~0,04 s) wie ein Hänger. Beide Fallen sind hier
> step-by-step ausgeschlossen.

---

## Schritt 1 — Code aktuell halten

```bash
cd gta-rust        # dein Repo-Ordner
git pull origin main
```

## Schritt 2 — Pflicht-Check: ist der DMA-Guard drin?

```bash
git log -1 --oneline
grep -c dma_running crates/gba-core/src/bus.rs
```

| Prüfling | Soll-Ergebnis |
|---|---|
| Commit | `605cb79 fix(core): DMA-Runaway-Guard gegen Endlosschleifen bei CNT_L=0` (oder neuer) |
| `grep -c` | **8** |

Weicht etwas ab:

- Commit falsch → Schritt 1 wiederholen.
- Immer noch falsch → du bist in einem Fork: `git remote -v` prüfen, erwartet
  `https://github.com/compuai-net/gta-rust.git`.
- `grep` = 0 → der Guard fehlt in diesem Baum — **nicht weiterbauen**.

## Schritt 3 — Build (zwingend `--release`)

```bash
cargo build --release -p gba-gui
```

- Soll-Ausgabe: `Finished \`release\` profile ...`
- Artefakt: `target/release/gba-gui` (Linux) bzw. `target\release\gba-gui.exe` (Windows)

> ⚠️ **Ohne `--release`:** ~30× langsamer (~1 s/Frame) → wirkt wie eingefroren,
> ist aber nur langsam. Das ist die häufigste Fehlerquelle.
> Hinweis VM/Container: bei knappen PID-Limits ggf.
> `RAYON_NUM_THREADS=2 cargo build --release -p gba-gui`.

## Schritt 4 — Starten (BIOS liegt im Repo, nicht separat nötig)

```bash
# Linux
./target/release/gba-gui DeinRom.gba --bios crates/gba-tests/bios/emibios_gba_bios.bin

# Windows (PowerShell/CMD)
.\target\release\gba-gui.exe DeinRom.gba --bios crates\gba-tests\bios\emibios_gba_bios.bin
```

Ohne `--bios` bleiben kommerzielle ROMs (Zelda/Castlevania) weiß oder hängen —
emibios ist bei ihnen Pflicht.

Weitere Optionen: `--scale N`, `--audio`, `--throttle`, `--help`.

## Schritt 5 — Selbstcheck: Headless-Lauf endet von selbst

```bash
./target/release/gba-gui DeinRom.gba \
    --bios crates/gba-tests/bios/emibios_gba_bios.bin --frames 600
```

- Der Lauf endet nach **< 60 s** mit einer Zeile wie
  `gui: frames=600 cycles=168735965 emuMs/frame~...`
- `emuMs/frame` im **Hunderusender-Bereich** → falscher (Debug-)Build, zurück zu Schritt 3.
- Erwartetes Bild: **Castlevania** → KONAMI-Logo (Title); **Zelda** → Fenster
  offen, Inhalt weiß (dokumentiertes präexistentes Rendering-Gate, **kein Hänger**).

---

## Wenn es trotzdem hängt — Entscheidungspfad

1. Commit ≠ `605cb79` → Schritt 1–2 korrigieren.
2. `grep -c dma_running` = 0 → Guard fehlt im Baum.
3. Ohne `--release` gebaut → Schritt 3 wiederholen.
4. Headless (Schritt 5) läuft, Fenster hängt → OS-spezifisch. Bitte melden mit:
   OS + exakter Startzeile + Ausgabe von Schritt 2.
5. Headless hängt selbst → CLI-Trace mitgeben:
   `target/release/gba-cli DeinRom.gba --bios ... --frames 600 --trace hang.log`
   und `hang.log` mitschicken.

## Verifikationsstand (VM, 14.12.2026)

- `main` = `605cb79`, Test-Suite 213/213 grün.
- Live-A/B (`gba-cli`, identische Parameter `--bios emibios --frames 600`):
  - **Pre-Guard** (`f0a6ddd`, main minus Guard): Zelda UND Castlevania →
    SIGSEGV (exit 139) nach ~3 s, kein PNG — Stack-Overflow.
  - **Post-Guard** (`605cb79`): beide ROMs → exit 0 in ~22 s;
    Castlevania rendert das KONAMI-Logo; Zelda läuft sauber durch (weiß,
    präexistent). Frame-Budget exakt: 600 × 280 896 Zyklen.
- Nicht gegen echte Hardware verifiziert.

Siehe auch: `docs/zelda-hang.md` (historisch) und
`docs/COMMERCIAL-ROM-BOOT.md`.
