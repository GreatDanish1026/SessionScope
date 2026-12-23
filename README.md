# SessionScope

Automatic game performance tracking for Windows and Linux. SessionScope runs in the tray, notices when a game starts, logs the whole session (frame times, CPU, GPU, temperatures, memory, latency) and shows summaries and trends per game. It also checks the system and driver settings that affect games (on Windows and on Linux), sets a game's NVIDIA driver settings without the NVIDIA app on Windows, and tests a change against your own sessions.

![Home](docs/screenshots/home.png)

**Version 2.0.0.** Free and open source (MIT). Windows 10 / 11, 64-bit, and 64-bit Linux (see [Linux](#linux)).

## Install

Download `SessionScope_2.0.0_x64-setup.exe` from [Releases](https://github.com/GreatDanish1026/SessionScope/releases) and run it. It installs for your account only (no administrator prompt) and keeps itself up to date: new versions are offered in the sidebar and in Settings → About, and every update download is signature-checked before it installs. The installer itself is not code-signed yet, so Windows SmartScreen may ask you to confirm the first run (More info → Run anyway).

On first start a short setup walks through:

1. **Your games**: found automatically in Steam, Epic, GOG, EA app, Ubisoft Connect, Xbox app and your own library folders.
2. **Frame capture**: PresentMon needs membership in the Windows *Performance Log Users* group. One Windows prompt adds you; after the next sign-in frames are recorded with no prompts or administrator rights.
3. **CPU temperature (optional)**: see below.
4. **In-game overlay** and **Start with Windows**.

Uninstall from Windows Settings → Apps. The uninstaller asks whether to delete your sessions too (kept by default) and removes the CPU-temperature helper if it was set up.

## Linux

Download `SessionScope_2.0.0_amd64.AppImage` from [Releases](https://github.com/GreatDanish1026/SessionScope/releases), make it executable (`chmod +x SessionScope_2.0.0_amd64.AppImage`, or Properties → Executable in your file manager) and run it. Keep it where it is: the menu entry and the updater use that file. It needs no root and keeps itself up to date the same way. Tested on Bazzite (Fedora Atomic, KDE Plasma on Wayland) with an NVIDIA card; it needs glibc 2.38 or newer.

- At start it installs its Vulkan layer for your account (`~/.local/share/sessionscope`, `~/.local/share/vulkan/implicit_layer.d`) and a menu entry. The layer records each game's frames and draws the overlay inside it, the way MangoHud does. It only loads into games started with the Steam launch option `SESSIONSCOPE_LAYER=1 %command%` (put it in front of any options you already have). A game started without it is still tracked, with no frames: the log and the game's page say the option is missing.
- Proton games (DirectX 11 and 12 through DXVK and VKD3D-Proton) and native Vulkan games are covered. HDR games keep the overlay's colours (HDR10 and scRGB); Proton games need `PROTON_ENABLE_WAYLAND=1 PROTON_ENABLE_HDR=1` and Proton-GE or another Proton that supports them for HDR.
- Games come from Steam. Proton games are matched by their Steam app id.
- NVIDIA cards are read through the driver (NVML); AMD and Intel GPUs through the kernel's DRM driver (amdgpu, i915, xe): load, clock, temperature, and for AMD memory use and power (none on an APU, whose power reading is the whole chip's). On a PC with several GPUs the readings follow the one the game draws on. CPU temperature comes from the kernel's sensors (`k10temp`, `zenpower`, `coretemp`) with no setup.
- The overlay hotkey is a desktop shortcut (XDG GlobalShortcuts): your desktop asks once, and you change it in its shortcut settings.
- PC checks read the Linux side without root: CPU power profile and frequency driver (amd-pstate, intel_pstate), SMT, GameMode, NTSync, the Proton each game ran on, `vm.max_map_count`, the kernel's split lock slowdown, Vulkan layers that load into every game, Resizable BAR, memory speed (from udev's copy of the DMI tables) and game drives (hard disk, free space, NTFS). Each session records SMT, GameMode, Proton version, NTSync and Wine's display driver (Wayland or X11) for Compare.
- Windows-only: NVIDIA driver settings, RTSS, PC latency and DLSS Frame Generation counting (both come from PresentMon).
- Notifications go through your desktop's notification server; Start at login writes an entry in `~/.config/autostart`.
- Data is in `~/.local/share/com.greatdanish.sessionscope/`.

## How detection works

- The library is scanned at start, every 10 minutes and on **Rescan**. Games found by two stores in the same folder are merged (Steam wins over Ubisoft/EA registrations).
- Every second the process list is checked. A process belongs to a game when its exe lives inside the game's install folder; crash reporters, anti-cheat services and installers never count.
- A session starts once the game has been running for 10 seconds (launcher blips are ignored) and ends 10 seconds after its last process exits, so a game that restarts itself stays one session.
- Tools sold on Steam that run all the time (Wallpaper Engine, Lossless Scaling, DSX) are ignored by default; any game can be ignored or tracked from the Games page.
- While a game runs, a bundled PresentMon 2.5.1 records its frames (filtered to the game's exe names, own ETW session per game). It needs admin rights **or** membership in the Windows *Performance Log Users* group. On Linux SessionScope's Vulkan layer takes PresentMon's place and Proton games are matched by their Steam app id (see [Linux](#linux)).
- Frames are grouped into seconds; each second keeps only its busiest swap chain, so launcher or overlay windows never mix in. Each session stores per-second samples and a 0.1 ms frame-time histogram, from which the average, 1% and 0.1% lows and the 99th percentile are computed (checked against PresentMon's own CSV: within 0.3%).
- Games no store knows (emulators, games copied into a folder) can be added by their .exe on the Games page, and an unknown app that runs full screen on the GPU for 30 seconds is offered as a game ("Track this as a game?"). Hardware is read once a second while a game runs: the GPU the game draws on (it follows the game on PCs with two GPUs): NVIDIA cards through NVML (load, clocks, temperature, power, VRAM, fan, throttle reasons), AMD and Intel GPUs through Windows' own GPU counters (load, VRAM, temperature, memory clock; no core clock or power draw), CPU total and busiest core, RAM in use, and the game process's CPU share and working set. Samples are written in batches every 5 s; session summaries are saved every 30 s so a crash keeps them. Collector cost: about 0.1% CPU plus 0.1% for PresentMon.
- A stutter is a frame over 2.5× the previous second's median and at least 10 ms longer. When the frame rate drops and stays lower for a second or more (a menu, a cutscene), frames are judged by the new pace.
- Activity is written to `sessionscope.log` in the data folder.

## Tray and startup

- Closing the window keeps SessionScope in the tray (setting); minimizing can too. In the tray the window and its WebView are destroyed, so only the small tracking core runs while you play. Click the tray icon to open it again; the tray menu has Pause tracking, Start with Windows and Quit.
- Start with Windows uses your account's Run entry (no administrator rights, no UAC) and starts in the tray by default.
- Frame capture without administrator rights needs membership in Performance Log Users. Settings shows whether capture is ready and, if not, offers to join the group (one UAC prompt, active after the next sign-in).
- Only one SessionScope runs: starting it again opens the existing window.

## Games and stats

![Games](docs/screenshots/games.png)

- Games shows every installed or played game as a cover grid (or a list), sortable by recently played, most played or name, with the average FPS on each cover and a "Playing" badge for the running game. Every cover has an Ignore button (with Undo) for launchers and tools that were picked up as games.
- Each game has a page: play time, sessions, average FPS and 1% low (weighted by session length), stutters per hour, best and weakest session (sessions of a minute or more), play time per day for the last 30 days, and every session with its lows, stutters, GPU load, temperature and present mode.
- Trends on the game page show FPS, stutters per hour or latency over time, per session or per day, with a dashed line wherever the game version, the GPU driver or the game's setup (DLSS version, mods) changed. Click a point to open that session.
- Cover art comes from Steam's own local cache first (no download). For the rest, SessionScope asks Steam's public store once per game: by app id for Steam games, by name for games from other stores (only an exact title or an edition of it is accepted). Images are kept in the data folder. Settings → Library turns downloads off.

![Game page](docs/screenshots/game.png)

## PC checks, driver settings and experiments

![PC checks](docs/screenshots/pc-checks.png)

- **PC checks** (sidebar) reads Windows, BIOS and driver settings that affect games: Memory Integrity, SMT, hardware-accelerated GPU scheduling, Game Mode, Game Bar background recording, optimizations for windowed games, power plan, Resizable BAR, the NVIDIA shader cache, memory speed and the drives your recent games are on. It explains each one and opens the right Windows page; it changes nothing itself except the NVIDIA shader cache size, on request. On Linux it reads the Linux equivalents (see [Linux](#linux)) and changes nothing.
- **NVIDIA driver settings** on a game's page are the NVIDIA app's per-game settings, read and written through NVAPI's driver profiles, so they work without the NVIDIA app installed:
  - Frame rate and latency: max frame rate, V-Sync, low latency mode, preferred refresh rate, power management mode.
  - DLSS overrides: Super Resolution model (Latest, M, L, K, J) and mode (DLAA to Ultra Performance), Ray Reconstruction model (Latest, F, D), Multi Frame Generation fixed 2x to 6x or dynamic up to 3x to 6x, and the dynamic target frame rate.
  - Resizable BAR.

  Each setting shows what applies when it is left at Default (the global value or NVIDIA's own for the game) and is saved the same way the NVIDIA app saves it, so both apps show the same values. Profiles NVIDIA made for a game need administrator rights: SessionScope then asks Windows and writes only that setting with a short-lived copy of itself (`--nvdrs-set`, which accepts nothing but these settings). Smooth Motion is not offered: the driver doesn't let programs other than the NVIDIA app set it.

![NVIDIA driver settings](docs/screenshots/driver-settings.png)

- **Experiments** on a game's page change one thing (Memory Integrity, SMT, a driver frame cap, Resizable BAR or DXVK; on Linux SMT) for a few sessions and compare them with the sessions without it. Each session records that state, so the verdict uses only matching sessions; it needs 20 minutes of play per side and calls a result only when it is larger than the session-to-session spread. Frame caps are judged on smoothness (1% low against the average). Driver changes and DXVK are kept or undone with one click.
- **DXVK (experimental, Windows)** is offered for games whose last sessions clearly used DirectX 9 or 11. The hint looks at the slowest tenth of recent play: below the frame-rate limit with the graphics card at most 80% busy is worth a try, 90% or more is not. It adds DXVK's DLLs and a `dxvk.conf` to the game's folder without overwriting anything, records their hashes, and removes only those exact files (and DXVK's logs). It is refused for known anti-cheat, ReShade, a folder whose place for the DLL is taken, and 32-bit games without the 4 GB flag. Games whose exe also knows DirectX 12, or doesn't name DirectX 11 itself (many Unity games), aren't offered. Turn it off before uninstalling SessionScope.

![Experiments and before and after](docs/screenshots/experiments.png)

## Session analysis

![Session](docs/screenshots/session.png)

- Sessions lists every session, searchable by game or tag. Open one (also from Home or a game page) for its full analysis.
- A verdict says what held the frame rate back, second by second: the GPU, the CPU, a frame cap / V-Sync, or a mix.
- One timeline: what limited each second, FPS, frame time with every stutter marked, GPU and CPU load, GPU and CPU temperature and memory. Hover any chart and all of them show the same second; drag to zoom, double-click to reset. A game that closes and comes back within the session (directly or through its launcher) is marked on it.
- **Frame generation:** PresentMon counts DLSS-generated frames as ordinary ones; SessionScope tells them apart, so a session shows what reached the screen next to what the game rendered, the share of generated frames and the delay frame generation adds.
- **Latency:** in games that fully support NVIDIA Reflex or Intel XeLL latency reporting, sessions record PC latency, from input to the frame on screen.
- **VRAM nearly full:** a session that spent 30 seconds or more with the graphics card's memory 95% full says so, with how many of its stutters came in that time.
- The frame-time distribution and the worst stutters with their time in the session.
- Compare with another session of the same game, and add notes and tags (e.g. "DLSS Quality", "new driver").
- Before and after on the game page: sessions with a tag against those without, one game version, Steam build or driver against another, frame generation on against off, or the PC state recorded with each session (Memory Integrity, SMT, the driver frame cap and Resizable BAR; on Linux SMT, GameMode, the Proton version, NTSync and Wine's display driver), with the group's own lows, stutters per hour and limit.
- Each session records the game's version (and Steam build) next to the GPU driver version, so a change can be traced to a game or driver update.
- Worst hitches: stutters within 3 s of each other form one hitch; the session page lists the ten with the most stutters, with their times, slowest frame and whether a burst of data read came just before them. That is a hint, not a measured cause, and counts only when at most a quarter of the smooth seconds have such a burst too. The timeline has a chart of the data the game read per second (from Windows' per-process I/O counters, on Linux `/proc/<pid>/io`: disk or file cache).
- Each session also lists the upscalers, frame generation and mods the game loaded (DLSS / Frame Generation / Ray Reconstruction, FSR, XeSS, ReShade and its add-ons, RenoDX, REFramework, UE4SS, OptiScaler, Special K, ASI mods) with their versions, read from the DLLs in the game's process. Before and after can split sessions by them. Games whose process Windows won't let SessionScope read (some anti-cheat) record nothing.
- Loading screens and menus are detected and left out of the lows, stutters and average.
- Export one session or all of them as CSV (per second) or JSON (per second plus the frame-time histogram).
- A notification (Windows, or your Linux desktop's) after each session of a minute or more sums it up (average, 1% low, stutters); click it to open the session.

![Timeline](docs/screenshots/timeline.png)

![Worst hitches and frame-time distribution](docs/screenshots/distribution.png)

## CPU temperature

On Linux the CPU temperature comes from the kernel's sensors, with no setup. Windows gives normal programs no CPU temperature, so there SessionScope reads it through the free [PawnIO](https://pawnio.eu) driver (also used by FanControl and LibreHardwareMonitor) with its signed AMD (Zen) and Intel modules.

- PawnIO only answers administrators. **Set up** in Settings asks Windows once, then copies a small helper into `C:\Program Files\SessionScope\Sensors` (where only administrators can change it) and registers a hidden scheduled task for it.
- SessionScope starts the helper through that task with no prompt; the helper reads the sensor once a second, shares only the numbers (read-only to your account) and exits a few seconds after SessionScope closes. It takes no input from the app.
- The temperature is stored with each second of a session (average and maximum per session), drawn beside the GPU temperature, exported and shown on the overlay.
- **Remove** in Settings (or uninstalling) deletes the task and the helper. Without PawnIO or the setup, everything else works as before.

## In-game overlay

![Centered overlay](docs/screenshots/overlay-center.png)

- On Linux the Vulkan layer draws the overlay inside every game started with its launch option, in SDR and HDR; Wayland has no see-through window on top of games, so the rest of this section is about Windows.
- By default SessionScope draws the overlay in its own see-through window: nothing is loaded into the game and no other software is needed. It stays on top, ignores the mouse, never takes focus and is left out of Alt+Tab.
- It appears while a logged game is the foreground window and hides when you switch away. Ctrl+Shift+F10 (changeable) turns it on and off.
- Shows live FPS and frame time, the 1% low, a frame-time graph with spikes marked, GPU load / temperature / power, CPU load, temperature and busiest core, VRAM and RAM as used / total. The background is fully transparent by default; text has a crisp dark outline so it reads on bright and dark scenes. An optional backdrop can be raised in Settings.
- Positions: the four corners (full card or compact line) or centered along the top or bottom edge (one line). Size, metrics and backdrop are set in Settings, with a live preview.
- Works in borderless and windowed games, the usual mode for DX12. Exclusive fullscreen cannot show another window on top; Home says so for such a game. Tested with Resonance (DX12 borderless): present mode stays Hardware: Independent Flip with the overlay on.
- **Overlay inside the game** (optional, per game, on the game's page): for exclusive-fullscreen games, SessionScope loads a small module (`SessionScopeOverlay.dll`, Dear ImGui + MinHook) into the game once it shows its first frames and draws the same overlay into the game's own frames. DirectX 11 and 12, 64-bit games only. HDR games (scRGB and HDR10) keep the overlay's colours, matched to Windows' SDR content brightness. Works with DLSS Frame Generation (tested in Resonance). Games with known anti-cheat (Easy Anti-Cheat, BattlEye, EA, Vanguard and others, found in the game folder or its process) are refused, because loading into them can be treated as cheating. The module writes a log next to SessionScope's own.
- Optional: when RTSS is running, Settings offers "Also show in RTSS", which adds SessionScope's numbers to RTSS's on-screen display (that also reaches exclusive-fullscreen games). Off by default; nothing depends on it.

## Build

Requirements: Rust (stable), Node.js 20+, WebView2 (part of Windows 11), Visual Studio 2022 or Build Tools with the C++ workload (for the in-game overlay module in `overlay-hook`, built by `build.ps1`). `-Release` signs the installer for the updater with a key in `%USERPROFILE%\.tauri\sessionscope.key` and writes the installer, its signature and `latest.json` to `release\v<version>`. The release notes are the version's section of `CHANGELOG.md` (copied to `notes.md` and into `latest.json`); the app shows the same section once after it updates itself, so a version without a section fails the build and the tests.

```powershell
.\build.ps1            # debug build -> src-tauri\target\debug\sessionscope.exe
.\build.ps1 -Dev       # run with hot reload
.\build.ps1 -Test      # Rust unit tests
.\build.ps1 -Release   # release build + installer
```

On Linux, `build.sh` does the same (Rust, Node.js, a C++ compiler, the Vulkan headers, glslang, and WebKitGTK 4.1 development files): `./build.sh` (debug), `./build.sh --test`, `./build.sh --release` (the Vulkan layer in `linux-layer`, then the AppImage; signed with `~/.tauri/sessionscope.key` when it exists, with the AppImage, its signature and `latest.json` in `release/v<version>`). For a release of both, copy Windows' `release\v<version>\latest.json` there first: build.sh adds the Linux entry to it, so one `latest.json` serves both.

## Data

Sessions are stored in `%LOCALAPPDATA%\com.greatdanish.sessionscope\sessionscope.db` (SQLite; on Linux `~/.local/share/com.greatdanish.sessionscope/sessionscope.db`). Schema changes are applied automatically on start; a database from a newer version is refused rather than modified.

Settings → Data shows the database size and can keep sessions for a set time, or keep only the summaries of older sessions (the per-second timelines take most of the space). Sessions and a game's whole history can be deleted from their pages.

Everything stays on this PC. The only network requests are the update check (GitHub releases) and cover art from Steam's store (game names only, and only while that setting is on).

![Settings](docs/screenshots/settings.png)

## Design

Dark surfaces with a validated, colour-blind-safe series palette; each metric keeps one colour everywhere (FPS blue, frame time orange, GPU aqua, CPU magenta, temperature red, VRAM violet, power amber, RAM green). Tokens live in `src/styles.css`.

## Credits

Frame capture uses [PresentMon](https://github.com/GameTechDev/PresentMon) 2.5.1 by Intel (MIT). CPU temperature uses the [PawnIO](https://github.com/namazso/PawnIO.Modules) modules by namazso (LGPL-2.1, unmodified). The DXVK experiment uses [DXVK](https://github.com/doitsujin/dxvk) 3.2.1 by Philip Rebohle and contributors (zlib, unmodified). The in-game overlay uses [Dear ImGui](https://github.com/ocornut/imgui) 1.92.5 by Omar Cornut (MIT) and [MinHook](https://github.com/TsudaKageyu/minhook) by Tsuda Kageyu (BSD-2-Clause). On Linux the overlay uses Dear ImGui's Vulkan backend and the [Inter](https://rsms.me/inter/) font by Rasmus Andersson (SIL OFL 1.1), and the hotkey uses [ashpd](https://github.com/bilelmoussaoui/ashpd) (MIT). Built with Tauri, React, uPlot, SQLite and Lucide icons.
