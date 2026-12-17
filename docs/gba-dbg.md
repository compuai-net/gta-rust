# gba-dbg — Live GBA Step-Debugger (HTTP Server)

Ein lokaler HTTP-Server, der den GBA-Emulator als Step-Debugger antreibt.
Der Emulator läuft in einem Worker-Thread; die HTTP-API erlaubt Steps,
Trace, Register, Watchpoints, Breakpoints, Save und Resume.

## Build & Start

```powershell
cd C:\Users\Eric\work\gta-rust
cargo build --release -p gba-dbg

# Mit Zelda + emibios:
$env:PATH = "vendor\sdl2\SDL2-2.32.8\lib\x64;$env:PATH"
.\target\release\gba-dbg.exe --rom "roms\Legend of Zelda, The - The Minish Cap (USA).gba" --bios "C:\Users\Eric\Downloads\gba_bios.bin" --port 7777
```

Der Server lauscht auf `http://127.0.0.1:7777`.

## REST API

### `GET /state`
Vollständiger State: Register, CPSR, PC, Cycles, Thumb/Halt-Flag,
Disasm am PC, Pause/Running, Trace-Länge.

**Beispiel:**
```powershell
Invoke-WebRequest -Uri "http://127.0.0.1:7777/state" -UseBasicParsing |
  Select-Object -ExpandProperty Content
```

### `GET /regs`
Register-File (r0..r15) + CPSR + PC + Thumb-Flag.

### `POST /step?n=N`
Steppe `N` Instructions (default 1). Jede Instructions wird im
Trace-Ringbuffer recorded (pc, raw, disasm, register, cpsr).

**Beispiel:**
```powershell
Invoke-WebRequest -Uri "http://127.0.0.1:7777/step?n=10" -Method POST -UseBasicParsing
```

### `POST /run?cycles=N`
Run bis `cpu.cycles >= N` (absolute Cycle-Zahl, nicht Delta).

### `POST /resume`
Run kontinuierlich (frame-by-frame) bis ein Breakpoint/Watchpoint
trefft oder das Budget (~1s) erschöpft ist. Der Worker prüft
non-blocking auf neue Commands (Step/RunTo/Quit).

### `GET /trace?last=N`
Die letzten `N` Instructions aus dem Ringbuffer (default 64, max 4096).
Jede Entry enthält: seq, cycle, pc, raw, thumb, disasm, cpsr, r[0..15].

**Beispiel:**
```powershell
Invoke-WebRequest -Uri "http://127.0.0.1:7777/trace?last=5" -UseBasicParsing |
  Select-Object -ExpandProperty Content
```

### `POST /watch?addr=0x..&mask=0xFFFFFFFF&enabled=true`
Toggle einen Watchpoint. **Aktuell deferred** (Memory-Write-Watchpoints
erfordern einen Bus-Trace-Hook; noch nicht implementiert).

### `POST /bp?addr=0x..&enabled=true`
Toggle einen Code-Breakpoint (stop-before at pc). Der Worker prüft
vor jedem Step, ob `pc` in der Breakpoint-Liste ist.

### `GET /stack`
Best-Effort Call Stack: SP + LR. Wenn LR ein Code-Adresse ist
(0x08000000..0x09000000), wird er als Frame gelistet.

### `POST /save`
Flush den Cartridge-Save (`.sav`-Datei schreiben).

### `POST /quit`
Server herunterfahren.

## Architektur

```
┌─────────────────┐
│   HTTP Client   │  (curl, Invoke-WebRequest, Browser)
└────────┬────────┘
         │ HTTP/1.1
         ▼
┌─────────────────┐
│  gba-dbg (main) │  HTTP-Server-Thread (std::net::TcpListener)
│                 │  Router -> Handlers -> Cmd-Channel
└────────┬────────┘
         │ mpsc::Channel<Cmd>
         ▼
┌─────────────────┐
│  Worker Thread  │ owns Machine (Bus/Cpu/Ppu/APU)
│  (64 MiB stack) │ Steps, Runs, Toggles Watchpoints/BPs
└─────────────────┘
```

- **Machine ist !Send** (enthält RefCell, Box, Vec) — daher lebt sie
  nur im Worker-Thread.
- **HTTP-Thread** sendet `Cmd` über einen `mpsc::Channel` und liest
  shared State (Trace-Ring, Watchpoints, Breakpoints) über `Arc<Mutex<>>`.
- **JSON** ist hand-rolled (gba-core hat keine serde-Dependency).
- **HTTP/1.1** ist minimal (kein keep-alive, ein Connection at a time).

## Bekannte Limitationen

1. **Snapshot wird nicht aktualisiert**: `/state` und `/regs` zeigen
   leere Register, weil der Worker den Snapshot nicht nach jedem
   Step/Run refreshed. Fix: Worker schreibt nach jedem Cmd in einen
   shared `Snapshot` (Arc<Mutex<Option<Snapshot>>>).

2. **Memory-Reads** (`/mem`) sind ein Placeholder: Worker-Roundtrip
   erforderlich (Bus-Zugriff ist !Send). Workaround: `GBA_DUMP_MEM`
   env-var im gba-cli nutzen.

3. **Watchpoints** auf Memory-Writes sind deferred: Erfordern einen
   Bus-Trace-Hook (`set_mem_trace`), der nach jedem Write prüft, ob
   die Adresse in der Watch-Liste ist.

4. **Step-Over/Step-Into** (Function-Level): Nicht implementiert.
   Der Step-Befehl ist Instruction-Level. Step-Over würde erfordern,
   den LR/Stack zu tracken und bis zum Return zu steppen.

## Verwendung als Live-Debugger

```powershell
# 1. Server starten
.\gba-dbg.exe --rom zelda.gba --bios gba_bios.bin --port 7777

# 2. Step 100 Instructions
Invoke-WebRequest -Uri "http://127.0.0.1:7777/step?n=100" -Method POST

# 3. Trace ansehen
Invoke-WebRequest -Uri "http://127.0.0.1:7777/trace?last=10" -UseBasicParsing |
  Select-Object -ExpandProperty Content | ConvertFrom-Json |
  Select-Object -ExpandProperty trace | Format-Table seq, pc, disasm

# 4. Breakpoint setzen bei einer Adresse
Invoke-WebRequest -Uri "http://127.0.0.1:7777/bp?addr=0x08000120&enabled=true" -Method POST

# 5. Resume bis Breakpoint
Invoke-WebRequest -Uri "http://127.0.0.1:7777/resume" -Method POST

# 6. Save flushen
Invoke-WebRequest -Uri "http://127.0.0.1:7777/save" -Method POST

# 7. Quit
Invoke-WebRequest -Uri "http://127.0.0.1:7777/quit" -Method POST
```

## Nächste Schritte

1. **Snapshot-Aktualisierung**: Worker schreibt nach jedem Cmd in
   `Arc<Mutex<Option<Snapshot>>>`, damit `/state` und `/regs` echte
   Register zeigen.

2. **Memory-Reads**: Worker liest `bus.read32(addr)` und schreibt in
   einen shared Buffer, den der HTTP-Thread kopiert.

3. **Watchpoints**: `bus.set_mem_trace(hook)` registrieren, der Hook
   prüft nach jedem Write die Watch-Liste.

4. **Step-Over/Step-Into**: LR/Stack-Tracking + Return-Detection.

5. **GDB Remote Serial Protocol**: Kompatibilität mit gdb / gdbserver
   für native Debugging-Tools.