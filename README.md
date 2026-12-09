# SessionScope

Automatic game performance tracking for Windows. SessionScope runs in the tray, notices when a game starts, logs the whole session (frame times, CPU, GPU, temperatures, memory) and shows summaries and trends per game.

Status: **Stage 1** — installed-game discovery (Steam, Epic, GOG, EA app, Ubisoft Connect, Xbox app, user library folders) and automatic session start/end. Frame and hardware logging come in Stages 2–3. See [docs/ANALYSIS.md](docs/ANALYSIS.md) for the design and the stage plan.

## How detection works

- The library is scanned at start, every 10 minutes and on **Rescan**. Games found by two stores in the same folder are merged (Steam wins over Ubisoft/EA registrations).
- Every 2 seconds the process list is checked. A process belongs to a game when its exe lives inside the game's install folder; crash reporters, anti-cheat services and installers never count.
- A session starts once the game has been running for 10 seconds (launcher blips are ignored) and ends 10 seconds after its last process exits, so a game that restarts itself stays one session.
- Tools sold on Steam that run all the time (Wallpaper Engine, Lossless Scaling, DSX) are ignored by default; any game can be ignored or tracked from the Games page.
- Activity is written to `sessionscope.log` in the data folder.

## Build

Requirements: Rust (stable), Node.js 20+, WebView2 (part of Windows 11).

```powershell
.\build.ps1            # debug build -> src-tauri\target\debug\sessionscope.exe
.\build.ps1 -Dev       # run with hot reload
.\build.ps1 -Test      # Rust unit tests
.\build.ps1 -Release   # release build + installer
```

## Data

Sessions are stored in `%LOCALAPPDATA%\com.greatdanish.sessionscope\sessionscope.db` (SQLite). Schema changes are applied automatically on start; a database from a newer version is refused rather than modified.

## Design

Dark surfaces with a validated, colour-blind-safe series palette; each metric keeps one colour everywhere (FPS blue, frame time orange, GPU aqua, CPU magenta, temperature red, VRAM violet, power amber, RAM green). Tokens live in `src/styles.css`.

## Credits

Frame capture uses [PresentMon](https://github.com/GameTechDev/PresentMon) 2.5.1 by Intel (MIT).
