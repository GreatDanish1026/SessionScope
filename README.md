# SessionScope

Automatic game performance tracking for Windows. SessionScope runs in the tray, notices when a game starts, logs the whole session (frame times, CPU, GPU, temperatures, memory) and shows summaries and trends per game.

Status: **Stage 0** — project foundations (app shell, bundled PresentMon with integrity check, session database). See [docs/ANALYSIS.md](docs/ANALYSIS.md) for the design and the stage plan.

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
