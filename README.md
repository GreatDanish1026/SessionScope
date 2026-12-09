# SessionScope

Automatic game performance tracking for Windows. SessionScope runs in the tray, notices when a game starts, logs the whole session (frame times, CPU, GPU, temperatures, memory) and shows summaries and trends per game.

Status: **Stage 6** — installed-game discovery (Steam, Epic, GOG, EA app, Ubisoft Connect, Xbox app, user library folders), automatic session start/end, and frame capture with PresentMon (live FPS, per-second samples, 1% / 0.1% lows, stutters) and hardware telemetry (GPU via NVML, CPU per core, RAM, the game's own CPU and memory). Runs in the tray, can start with Windows, single instance. Has its own in-game performance overlay (no RTSS or other software needed), a cover-art game library and a page per game with totals, FPS trends and best / weakest sessions. See [docs/ANALYSIS.md](docs/ANALYSIS.md) for the design and the stage plan.

## How detection works

- The library is scanned at start, every 10 minutes and on **Rescan**. Games found by two stores in the same folder are merged (Steam wins over Ubisoft/EA registrations).
- Every second the process list is checked. A process belongs to a game when its exe lives inside the game's install folder; crash reporters, anti-cheat services and installers never count.
- A session starts once the game has been running for 10 seconds (launcher blips are ignored) and ends 10 seconds after its last process exits, so a game that restarts itself stays one session.
- Tools sold on Steam that run all the time (Wallpaper Engine, Lossless Scaling, DSX) are ignored by default; any game can be ignored or tracked from the Games page.
- While a game runs, a bundled PresentMon 2.5.1 records its frames (filtered to the game's exe names, own ETW session per game). It needs admin rights **or** membership in the Windows *Performance Log Users* group.
- Frames are grouped into seconds; each second keeps only its busiest swap chain, so launcher or overlay windows never mix in. Each session stores per-second samples and a 0.1 ms frame-time histogram, from which the average, 1% and 0.1% lows and the 99th percentile are computed (checked against PresentMon's own CSV: within 0.3%).
- Hardware is read once a second while a game runs: GPU load, clocks, temperature, power, VRAM, fan and throttle reasons through NVML (NVIDIA driver; other GPUs leave those columns empty), CPU total and busiest core, RAM in use, and the game process's CPU share and working set. Samples are written in batches every 5 s; session summaries are saved every 30 s so a crash keeps them. Collector cost: about 0.1% CPU plus 0.1% for PresentMon.
- A stutter is a frame over 2.5× the previous second's median and at least 10 ms longer.
- Activity is written to `sessionscope.log` in the data folder.

## Tray and startup

- Closing the window keeps SessionScope in the tray (setting); minimizing can too. In the tray the window and its WebView are destroyed, so only the small tracking core runs while you play. Click the tray icon to open it again; the tray menu has Pause tracking, Start with Windows and Quit.
- Start with Windows uses your account's Run entry (no administrator rights, no UAC) and starts in the tray by default.
- Frame capture without administrator rights needs membership in Performance Log Users. Settings shows whether capture is ready and, if not, offers to join the group (one UAC prompt, active after the next sign-in).
- Only one SessionScope runs: starting it again opens the existing window.

## Games and stats

![Games](docs/stage6-games.png)

- Games shows every installed or played game as a cover grid (or a list), sortable by recently played, most played or name, with the average FPS on each cover and a "Playing" badge for the running game.
- Each game has a page: play time, sessions, average FPS and 1% low (weighted by session length), stutters per hour, an FPS-by-session trend, best and weakest session (sessions of a minute or more), play time per day for the last 30 days, and every session with its lows, stutters, GPU load, temperature and present mode.
- Cover art comes from Steam's own local cache first (no download). For the rest, SessionScope asks Steam's public store once per game: by app id for Steam games, by name for games from other stores (only an exact title or an edition of it is accepted). Images are kept in the data folder. Settings → Library turns downloads off.

![Game page](docs/stage6-game.png)

## Session analysis

![Session](docs/stage7-session.png)

- Sessions lists every session, searchable by game or tag. Open one (also from Home or a game page) for its full analysis.
- A verdict says what held the frame rate back, second by second: the GPU, the CPU, a frame cap / V-Sync, or a mix.
- One timeline: FPS, frame time with every stutter marked, GPU and CPU load, GPU temperature and memory. Hover any chart and all of them show the same second; drag to zoom, double-click to reset.
- The frame-time distribution and the worst stutters with their time in the session.
- Compare with another session of the same game, and add notes and tags (e.g. "DLSS Quality", "new driver").

![Timeline](docs/stage7-timeline.png)

## In-game overlay

![Centered overlay](docs/stage5-overlay-center.png)

- SessionScope draws the overlay in its own see-through window: nothing is injected into the game and no other software is needed. It stays on top, ignores the mouse, never takes focus and is left out of Alt+Tab.
- It appears while a logged game is the foreground window and hides when you switch away. Ctrl+Shift+F10 (changeable) turns it on and off.
- Shows live FPS and frame time, the 1% low, a frame-time graph with spikes marked, GPU load / temperature / power, CPU load and busiest core, VRAM and RAM. The background is fully transparent by default; text has a crisp dark outline so it reads on bright and dark scenes. An optional backdrop can be raised in Settings.
- Positions: the four corners (full card or compact line) or centered along the top or bottom edge (one line). Size, metrics and backdrop are set in Settings, with a live preview.
- Works in borderless and windowed games, the usual mode for DX12. Exclusive fullscreen cannot show another window on top; Home says so for such a game. Tested with Resonance (DX12 borderless): present mode stays Hardware: Independent Flip with the overlay on.
- Optional: when RTSS is running, Settings offers "Also show in RTSS", which adds SessionScope's numbers to RTSS's on-screen display (that also reaches exclusive-fullscreen games). Off by default; nothing depends on it.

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
