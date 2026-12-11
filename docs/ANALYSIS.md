# SessionScope — Analysis

Date: 2026-12-09 · Target machine: Windows 11, RTX 5080 (driver 621.47)

## 1. What the app must do

| Requirement | Meaning in practice |
|---|---|
| Track performance while a game runs | Frame times (FPS, 1% / 0.1% lows, stutter), CPU/GPU load, clocks, temps, VRAM/RAM, power |
| Detect game launch automatically | While the app is running (window or tray), notice a game process start, begin logging, stop when it exits |
| Modern GUI with per-game summaries | Library of tracked games → per-game page (sessions, trends) → per-session page (charts) |
| Start with Windows (optional) | Toggle in Settings |
| Minimize to tray (optional) | Toggle in Settings; closing/minimizing hides to tray, collector keeps running |

Non-goals for v1: an injected in-game overlay (hooking each game's Present: anti-cheat risk, conflicts with ReShade / REFramework / Streamline), Linux, benchmarking automation. The overlay is instead SessionScope's own click-through window, which needs no other software; output to RTSS is an optional extra when RTSS is present (Stage 5).

## 2. What already exists to reuse

- **GameAtlas** (`E:\Game-Manager`, Tauri 2 + React + Tailwind) already has `performance_capture.rs` (2,192 lines): a *manual* 10–120 s capture that runs the bundled `PresentMon-2.5.1-x64.exe` (SHA-256 checked) with `--process_name … --output_file … --timed`, then parses the CSV (`MsBetweenPresents`, `MsCPUBusy`, `MsGPUTime`, `PresentMode`, swap chain) into averages, percentiles and findings, with history per game.
- GameAtlas also has `windows_performance_diagnostics.rs` (power plan, HAGS, Game Mode, overlays, drivers) and library scanners for Steam / Epic / GOG / Xbox.
- Nothing else in the GitHub account or on E: does continuous session logging.

The new app differs in one important way: **continuous, automatic, whole-session logging** instead of a timed capture. The CSV parser, percentile math and library scanners can be lifted; the capture loop is new.

## 3. Data sources

### Frame metrics — PresentMon (ETW)
- Reads the DXGI/D3D9/Vulkan present events from Event Tracing for Windows. **No injection into the game**, so it is safe with EasyAntiCheat / BattlEye and works on every API.
- Run it as a child process streaming CSV (`--output_stdout`, `--no_console_stats`, one `--process_name` per game exe) and parse line by line, instead of a timed file.
- Gives per frame: frame time, CPU busy, GPU busy/time, present mode, displayed vs. dropped, and in 2.x the frame type (separates **DLSS / FSR frame-generated frames** from rendered ones — relevant for your own DLSS-G add-ons) and PC latency where Reflex markers exist.
- **Needs elevation**: ETW sessions require admin or membership in the *Performance Log Users* group. This drives the autostart design (section 6).
- Alternative: Intel's PresentMon Service + `PresentMonAPI2.dll` (adds GPU telemetry), but it requires installing a system service. CLI bundling is simpler and already proven in GameAtlas.

### Hardware telemetry (sampled 1×/s)
| Metric | Source | Notes |
|---|---|---|
| GPU load, clocks, temp, power, VRAM, throttle reasons | **NVML** (`nvml.dll`, ships with the NVIDIA driver) | Load dynamically; no extra install |
| GPU load (any vendor fallback) | PDH `\GPU Engine(*)\Utilization Percentage` | Works for AMD/Intel, per process |
| CPU total + per core, process CPU | PDH `% Processor Utility`, `GetProcessTimes` | Per-core max shows main-thread bound games |
| RAM, process working set / commit | `GlobalMemoryStatusEx`, `GetProcessMemoryInfo` | |
| CPU temperature | Elevated helper via PawnIO | One UAC prompt at setup (Stage 8 item 5) |

### Derived stats
- Avg FPS, 1% low, 0.1% low, p99 frame time, frame-time variance, **stutter count** (frame > 2.5× rolling median and > 1 frame budget), % time below target refresh.
- **Bottleneck hint**: GPU busy ≈ frame time → GPU-bound; GPU idle with one core pinned → CPU/main-thread bound; frame time ≈ refresh interval → capped / V-Sync.
- Rendered vs. displayed FPS when frame generation is on.

## 4. Game detection

1. **Process watch**: poll a ToolHelp snapshot every 2 s (≈0 CPU) or use WMI `Win32_ProcessStartTrace` (event-driven, needs admin — available anyway since the collector is elevated). Start with polling; it is robust and simple.
2. **Is it a game?** Match the exe path against known install folders:
   - Steam: `libraryfolders.vdf` → `steamapps\appmanifest_*.acf` (`installdir`, name, appid)
   - Epic: `C:\ProgramData\Epic\EpicGamesLauncher\Data\Manifests\*.item`
   - GOG: `galaxy-2.0.db` (copy first)
   - Xbox / Game Pass: `E:\XboxGames`, `XboxGames\*\Content`
   - User-added folders/exes + per-exe ignore list (launchers, crash reporters, `UnrealCEFSubProcess`, anti-cheat bootstrappers)
3. **Launcher → real exe**: many games start a stub (`Game.exe` → `Game-Win64-Shipping.exe`, EA/Ubisoft launchers). Watch every process under the install folder and **log the one that actually presents frames** (most presents in the first 10 s).
4. Fallback heuristic for unknown games: a process that presents full-screen-sized swap chains for > 30 s → prompt "Track this as a game?".
5. Session ends when the process exits (grace period 10 s to merge restarts, e.g. shader-compile relaunches).

## 5. Storage

SQLite (one file in `%LOCALAPPDATA%\<app>`):

- `games` (id, name, store, appid, install path, exe names, icon)
- `sessions` (id, game_id, start, end, duration, summary stats, GPU/driver version, resolution, present mode, notes/tags)
- `samples` — **1 row per second**: fps, frame-time p50/p99/max, CPU %, max-core %, GPU %, clocks, temp, power, VRAM, RAM (~11k rows for a 3-hour session)
- `frame_histogram` per session: frame times in 0.05 ms buckets → **exact-enough 1% / 0.1% lows for the whole session** without storing every frame
- Optional: raw per-frame log compressed to a file per session (zstd), off by default, for deep dives.

Write in batches (every 5 s) so a crash loses at most a few seconds; mark unfinished sessions on next start.

## 6. Start with Windows, tray, elevation

Because PresentMon needs elevation, the usual autostart (HKCU `Run` key, which `tauri-plugin-autostart` uses) would trigger a UAC prompt every logon. Options:

| Option | UAC at logon | Notes |
|---|---|---|
| **A. Scheduled Task "at logon, run with highest privileges"** (recommended) | None | Created once from Settings (one UAC prompt when you tick the box); removing the tick deletes the task |
| B. Add user to *Performance Log Users* once, run unelevated | None | Needs sign-out after; some PresentMon fields may need admin anyway |
| C. Split into an elevated Windows service + unelevated UI | None | Cleanest long-term, more moving parts; consider for v2 |

Tray behaviour: tray icon with status (idle / logging *Game name*), menu: Open, Pause tracking, Start with Windows ✓, Quit. Settings: *Close button minimizes to tray*, *Start minimized*. When hidden, **destroy the webview** so the tray process stays ~20–40 MB; the collector lives in the Rust core and never depends on the window. Optional toast on session end ("Hogwarts Legacy — 2 h 14 m, 118 fps avg, 1% low 84").

## 7. Recommended stack

**Tauri 2 (Rust core) + React + Vite + Tailwind** — the same stack as GameAtlas, so code, build scripts and your familiarity carry over.

- Rust core: process watcher, PresentMon child + CSV stream parser, NVML/PDH sampler, SQLite (`rusqlite`), session aggregator; emits live events to the UI.
- Plugins: `tray-icon` (core), `tauri-plugin-single-instance`, `tauri-plugin-notification`, `tauri-plugin-updater` (later). Autostart via Task Scheduler (own code, `schtasks` or the COM API), not the autostart plugin.
- Charts: **uPlot** for frame-time / per-second time series (handles 100k+ points smoothly), Recharts or ECharts for summary bars and trends.
- UI design: dark, card-based dashboard: Home (now playing live card + recent sessions), Games grid with cover art (Steam `librarycache`), Game page (trend of avg FPS / 1% low per session, playtime, best/worst sessions), Session page (frame-time graph, FPS + CPU/GPU stacked charts, histogram, bottleneck verdict, compare-with-another-session).

Overhead budget: collector < 1 % of one core, PresentMon ≈ 1–2 % of one core while a game runs, no measurable FPS impact.

Alternative considered: C# / .NET 10 (WinUI 3 or WPF). Fine for Windows-only, but it would not share code with GameAtlas and WinUI packaging/tray support is clumsier. Not recommended.

## 8. Risks and open points

- **Elevation** — decided by section 6; everything else depends on it.
- Games that block ETW present events (very rare) or run in UWP sandboxes: PresentMon still works for Xbox app games in current versions; verify with one Game Pass title.
- Exclusive full-screen vs. flip model: present mode is logged so stats are interpretable.
- Frame-generation stats: verify PresentMon 2.5.1's frame-type column against one of your DLSS-G add-ons (e.g. DeadIsland2DLSS).
- Multiple GPUs / iGPU: pick the adapter the swap chain presents on (PresentMon reports it).
- Clock/thermal data on non-NVIDIA GPUs is limited to PDH load in v1.

## 9. Proposed milestones

1. **M1 — Collector (headless)**: process watch + game matching (Steam/Epic/GOG/Xbox), PresentMon streaming, NVML/PDH sampling, SQLite sessions. Verified by playing two games and checking the DB.
2. **M2 — Shell**: Tauri window, tray, close-to-tray, start minimized, Task-Scheduler autostart, single instance.
3. **M3 — UI**: Home / Games / Game / Session pages, live "now playing" card, charts.
4. **M4 — Polish**: session compare, stutter markers on the graph, CSV export, notifications, ignore/add-game UI, installer + updater, release.

## 10. Decision: standalone (2026-12-09)

Standalone app with its own repo and tray process. It copies GameAtlas's PresentMon parser and library scanners; GameAtlas can later read the tracker's SQLite file to show stats on its game pages.

## 11. Name candidates

| Name | Feel |
|---|---|
| **FrameLedger** | A ledger of every frame you played; clear, unused in your repos |
| **Framewise** | Short, modern, "wise about frames" |
| **PlayPulse** | Friendly, consumer-style; the pulse of your sessions |
| **Frametrace** | Technical; ties to ETW tracing |
| **SessionScope** | Describes the per-session focus |
| **Lowpoint** | Named after the stat that matters most (1% lows) |
| **GameGauge** | Plain and descriptive |
| **Afterframe** | Looking back after you play |

Pick before Stage 0 (it sets the repo, exe, app id `com.greatdanish.<name>` and data folder).

## 12. Stages

Each stage ends with something you can run and check.

**Stage 0 — Project setup**
Repo (private GitHub), Tauri 2 + React + Vite + Tailwind scaffold, app id, `build.ps1` (dev / release / -Install), bundled PresentMon 2.5.1 + licence + SHA-256 check, empty SQLite schema with migrations. *Done when:* an empty window opens and the DB file is created.

**Stage 1 — Game library and detection**
Steam / Epic / GOG / Xbox scanners (from GameAtlas), user-added games and ignore list, 2 s process watcher, launcher → real exe resolution, session start/end with 10 s grace. *Done when:* a log shows "Game started / ended" correctly for 3+ games from different stores, including one with a launcher stub.

**Stage 2 — Frame capture**
PresentMon child process streaming to stdout, CSV stream parser, per-second aggregates, frame-time histogram, frame-generation and present-mode columns, clean shutdown of the ETW session (no orphaned sessions after a crash). *Done when:* a session's avg FPS and 1% low match PresentMon's own capture of the same run within ~1 %.

**Stage 3 — Hardware telemetry**
NVML (GPU load, clocks, temp, power, VRAM, throttle reasons), PDH (CPU total + per core, per-process GPU fallback), RAM / process memory, batched SQLite writes, recovery of unfinished sessions. *Done when:* a 30-minute session is stored with all columns filled and the collector stays under 1 % CPU.

**Stage 4 — App shell: tray, autostart, capture rights**
Tray icon with status tooltip and menu (Open, Pause tracking, Start with Windows, Quit), close/minimize to tray, start in the tray, window and WebView destroyed when hidden, single instance, Settings page for these toggles. Autostart uses the per-user Run key instead of an elevated Scheduled Task: PresentMon works unelevated for members of Performance Log Users (verified 2026-12-09), so Settings shows the capture rights and offers to join that group with one UAC prompt rather than running the whole app elevated. *Done when:* after a reboot the app is in the tray with no UAC prompt and logs a game you launch.

**Stage 5 — Performance overlay**
SessionScope's own overlay, needing no other software: a transparent window that stays on top, ignores the mouse, never takes focus and is toggled by a global hotkey; shows live FPS, 1% low, frame time with a mini frame-time graph, GPU load / temperature / power, CPU load, VRAM; corner, size, opacity and which metrics are set in Settings; shown only while a game is logged. Works for borderless and windowed games (most DX12 "fullscreen" is borderless); true exclusive fullscreen cannot show a separate window, so the overlay says so once (e.g. a tray notice suggesting borderless). Optional extra, off by default and offered only when RTSS is found running: "Also show in RTSS" writes SessionScope's lines to RTSS's shared-memory OSD, which reaches exclusive-fullscreen games; nothing in the overlay depends on it. Check the overlay's cost with SessionScope's own data: present mode must stay Hardware: Independent Flip (no forced composition, VRR intact) and FPS unchanged with the overlay on vs. off. *Done when:* on a PC without RTSS the overlay shows over a borderless DX12 game, toggles by hotkey, and turning it on changes neither present mode nor average FPS beyond noise; with RTSS running, the optional output appears in its OSD.

*Built (2026-12-09):* the overlay is a second Tauri window (label `overlay`) created only while a logged game exists and the overlay is on; WS_EX_NOACTIVATE | TOOLWINDOW | TRANSPARENT | LAYERED re-asserted on every placement (the window library resets them), shown with SW_SHOWNOACTIVATE and kept HWND_TOPMOST, visible only while the game's process owns the foreground window, placed on that window's monitor. A 10 Hz loop pushes `overlay-data` (live FPS and median frame time from a 600-frame ring buffer that follows the session's main swap chain and pacing source, the last 180 frame times, and the latest telemetry). Live values go stale after 3 s without frames, because PresentMon hands frames over in batches. Positions: four corners (full card or compact line) plus top / bottom center (always one line, like a top-of-screen bar). Background transparent by default; text is white with a 2 px black outline painted behind the fill, which stays readable over white scenes where a soft shadow did not. Global hotkey via tauri-plugin-global-shortcut (Ctrl+Shift+F10, recorder in Settings; a key taken by another app is refused). RTSS output writes to RTSSSharedMemoryV2 (claims an empty OSD slot, owner "SessionScope", szOSDEx when v2.7+, clears it on exit) at 2 Hz. *Checked:* Resonance (DX12, borderless) with the overlay on stayed Hardware: Independent Flip, with gameplay 112–127 fps per second as before; the hotkey toggled it. *Not yet checked:* the RTSS output inside RTSS's OSD.

**Stage 6 — UI: dashboard and per-game stats**
Design system (dark, cards, typography), Home (live "now playing" card, recent sessions, totals), Games grid with cover art, Game page (playtime, trend of avg FPS / 1% low across sessions, best/worst sessions). *Done when:* every tracked game has a page with correct totals.

*Built (2026-12-09):* migration 5 adds `steam_appid`, `hero_path`, `logo_path`, `art_checked_at` to games. An art worker thread (own DB connection, runs at start and after each library scan) copies cover / hero / logo from `<Steam>/appcache/librarycache/<appid>/` (flat or one hashed folder deep; new games name the cover `library_capsule.jpg`), else downloads them via `IStoreBrowseService/GetItems` asset paths (hashed, so newer games work) with the old fixed CDN path as fallback; non-Steam games get their app id from `storesearch` by name, accepting an exact match or a pure edition suffix (never a sequel). Misses are retried after 7 days. Files live in `<data>/art/<game id>/`, served through Tauri's asset protocol (scope `$APPLOCALDATA/art/**`). On this PC all 26 tracked games got covers, Epic / GOG / EA / Ubisoft / Xbox included. `get_game_detail` returns the game, its sessions and server-side aggregates (length-weighted averages, stutters per hour over captured time, best / weakest among sessions ≥ 60 s), covered by a unit test that also checks the list view agrees. Charts: FPS by session (average blue + 1% low orange, validated pair: CVD ΔE 28), play time per day (single series). Known data caveat: sessions recorded before the frame-generation pacing fix (8a1bed7) overcount stutters and undercount lows.

**Stage 7 — UI: session analysis**
Session page: frame-time graph (uPlot) with stutter markers, FPS / CPU / GPU / temp charts on one timeline, frame-time histogram, bottleneck verdict, rendered vs. displayed FPS, notes/tags, compare two sessions. *Done when:* a known stutter (e.g. a shader-compile hitch) is visible and marked.

*Built (2026-12-09):* `get_session_detail` (new `analysis.rs`) returns the session, its per-second samples as column arrays, the 0.1 ms frame-time histogram, a per-second limit class and other sessions of the game to compare with. Limit per second (seconds under 5 fps skipped): GPU when load ≥ 92 % or GPU time ≥ 85 % of the median frame; CPU when the game's CPU time is ≥ 85 % of the frame; capped when GPU < 85 % and CPU < 75 %; else mixed; the verdict is the most common class over ≥ 10 s. Migration 6 adds `sessions.tags` (JSON array) next to `notes`; `set_session_notes`, `all_session_tags`, `list_sessions`. The session page draws six uPlot charts sharing one cursor (FPS (+ displayed FPS with frame generation, or the compared session), frame time median / slowest with stutter points, GPU, CPU total / busiest core, GPU temperature, memory), a limit strip, the distribution (re-binned to ≤ 70 bins, median and 99th guides, compared session as an outline), a worst-stutters table, a compare table with deltas, and notes / tags. GPU and CPU colours were re-picked: aqua and magenta are indistinguishable for deuteranopes (ΔE 1.9), so they live on separate charts. *Checked:* Resonance session 6: the 798.8 ms hitch at 0:30 is marked on the frame-time chart and heads the worst-stutters list; verdict GPU-limited 100 %; notes and tags saved and survived a reload. Compare checked with a second Resonance session (session 7: 101 vs 87 fps, 62 vs 113 stutters).

**Stage 8 — Polish and release**
Session-end notification, CSV / JSON export, data retention setting, delete session/game, About page with versions, installer (NSIS/MSI) + signed updater, README, 1.0.0 release. *Done when:* a clean install on the machine works end to end.

*Plan (2026-12-09):* the repo is public, so the updater (tauri-plugin-updater, signed with its own key) reads `latest.json` from GitHub releases; the installer itself ships without Authenticode signing (SmartScreen warns once; noted in the README). Added to the stage:
1. Loading screens out of lows and stutters: seconds that are loading / menu (very low fps or a frame far over the session's norm with the median just as long) are shaded on the timeline and left out of 1% / 0.1% lows, p99 and stutter counts; existing sessions are recalculated.
2. First-run setup page: stores found, Performance Log Users step, overlay hotkey, start with Windows.
3. Empty states for every page with no games or sessions.
4. The deferred checks (30-minute session, reboot / tray menu, RTSS OSD output) are part of the clean-install check.
5. **Done** (2026-12-09): CPU temperature. Windows' own sources are absent on the test PC and PawnIO's device refuses unelevated opens, so `sessionscope-sensors.exe` (src/bin, logic in src/sensors.rs) does the reading. Settings -> CPU temperature -> Set up runs it elevated once (one UAC prompt): it copies itself and the signed PawnIO modules (src-tauri/pawnio: AMDFamily17.bin, IntelMSR.bin, LGPL-2.1-or-later, unmodified) to Program Files\SessionScope\Sensors (admin-only, so the elevated task never runs a user-writable file) and registers the hidden task "SessionScope Sensors" (on demand, highest privileges, interactive user). The app runs the task at start (`schtasks /run`, no prompt); the helper reads AMD Tctl (SMN 0x59800) and CCD temps or Intel package temp (MSR 0x1A2/0x1B1) once a second under the shared Global\Access_PCI mutex, publishes them in read-only shared memory (Local\SessionScopeSensors, SDDL: SYSTEM/admins full, interactive read) and exits ~5 s after the app's Local\SessionScopeApp mutex goes. It takes no input from the app. Stored per second (`samples.cpu_temp_c`, migration 9) with session avg/max, shown dashed beside GPU temperature, in the summary, comparison, export and the overlay CPU line. Setup again when version.txt differs from the app; Remove undoes it. PawnIO itself is not installed by SessionScope (Settings points to pawnio.eu); HWiNFO fallback left out. Installer step: uninstaller must run `sessionscope-sensors.exe --uninstall` (elevated) when the task exists, and the bundle must place the helper + pawnio/*.bin next to the app.
*Built — loading screens (2026-12-09):* a second is loading when its median frame is ≥ 100 ms (under 10 fps); the seconds next to it, next to a gap without frames, and the first and last second of the session count as loading too (launch, splash, shutdown, and the long first frame after a load). The newest closed second waits one second for its neighbour before it is committed. Loading seconds stay in the samples (`samples.loading`) and the charts (grey bands) but are left out of the average FPS, 1% / 0.1% lows, p99, stutter count and the distribution; `sessions.loading_ms` records how much was left out. A session with no gameplay seconds at all keeps the all-frames numbers. Migration 7 re-scores older sessions from their samples (histogram frames of loading seconds removed as estimates: one at the second's max, the rest at its median). Frame time chart is now log scale so hitches over 250 ms keep their stutter dot. *Checked:* Resonance sessions 6 / 7: 1% low 13 → 15.5 and 18 → 20 fps, stutters 113 → 103 and 62 → 56; the lows stay low because Resonance hitches during gameplay (798 ms at 0:30 right after the menu, 450–760 ms mid-level) — those are real and stay counted.

*Built — first-run setup (2026-12-09):* a fresh install opens a one-page setup instead of the app: games found per store, frame capture rights (join Performance Log Users), overlay on/off + hotkey, Start with Windows (in the tray by default). Every step is optional; "Start using SessionScope" sets `app_settings.setupDone` and it never shows again. Databases that already hold sessions are marked done on load, so existing users never see it. `SESSIONSCOPE_DATA_DIR` points the app at another data folder (used to test a clean install). *Checked:* empty data folder → setup with 25 games found; finish → Home; restart → Home; the real data folder skips it.

*Built — empty states (2026-12-09):* shared EmptyState component (tinted icon, title, one line, optional action). Home recent sessions, Sessions page (no sessions at all: whole page; filtered: "Show all sessions"), Games (no match: "Show all games"; none found: scan again + library folder hint), game page "Not played yet". Game page banner falls back to the gradient when a store art path points at a missing file (was a broken-image icon on fresh installs).

*Built — delete + retention (2026-12-09):* "Delete session" on the session page and "Delete play history" on a game page, both behind an in-app confirmation naming what goes; a running session is refused, the game stays in the library. Settings → Data shows the database size and session count and has two limits: keep sessions (forever … 1 month) and keep detailed timelines (per-second samples dropped, summary + histogram kept, `sessions.timeline_pruned`, migration 8; never longer than sessions). Applied when changed, a minute after start and every 6 h; VACUUM after anything is removed. A pruned session page says so instead of showing empty charts. *Checked* on a copy of the real database (made and run outside the agent sandbox): 3-month timelines pruned the aged session (254 → 143 KB), session delete and game history delete worked, 3 new tests.

*Built — export, notification, About (2026-12-09):* Export on the session page (CSV: one row per second; JSON: summary + seconds + frame-time histogram) and "Export all" on the Sessions page (one row per session); the format follows the chosen extension, CSV has a BOM for Excel. Session-end Windows notification (game, length, average FPS, 1% low, stutters) for sessions of a minute or more, setting in Tracking with "Show an example"; sent with tauri-winrt-notification under the app's own AppUserModelID, registered per user at start (HKCUSoftwareClassesAppUserModelId, name + icon, no admin) so toasts say SessionScope in every build instead of PowerShell; clicking one opens that session (shows the window if it was in the tray). About: version, author, licence, GitHub / releases / issues, open data folder, show log, credits for PresentMon, Tauri, SQLite, uPlot, React, Lucide, and the privacy note. `open_target` only opens a fixed list of places. *Checked* outside the sandbox on a copy of the real database: all four exports written and readable, wrong extension refused, example notification shown, 4 new tests (51).

Installer (**done** 2026-12-09): per-user NSIS (`installMode: currentUser`, no admin prompt) into %LOCALAPPDATA%\SessionScope, silent WebView2 bootstrapper, PresentMon + PawnIO modules as resources next to the exe. The CPU-temperature helper is the app's own exe run with `--sensors-*` arguments (src/main.rs), so there is no second binary. installer-hooks.nsh (PREUNINSTALL, skipped for updates): runs `sessionscope.exe --sensors-uninstall` elevated when the Program Files helper exists, deletes HKCU\Software\Classes\AppUserModelId\com.greatdanish.sessionscope and the Run value. Tauri's own uninstaller checkbox "Delete the application data" (off by default) decides whether the database is kept. Updater: tauri-plugin-updater + plugin-process, endpoint GitHub releases/latest/download/latest.json, signed with %USERPROFILE%\.tauri\sessionscope.key (no password, never in the repo); `build.ps1 -Release` signs and writes release\v<version>\ (setup exe, .sig, BOM-free latest.json). App checks 20 s after start and every 6 h (quiet), Settings -> About -> Updates checks on demand and installs (blocked while a game is logged), the sidebar shows "Version x is ready". Version 1.0.0 in package.json, Cargo.toml and tauri.conf.json. The helper's version.txt holds the shared-memory protocol, so app updates do not ask for setup again.

Pre-release audits (2026-12-09). UX: pages now open at their top (the main scroll was carried between pages); the update row no longer says "up to date" after a failed background check; stutters per hour only from 10+ minutes of play (a 1-minute session showed 990/h), otherwise the count; "27 st." spelled out; game-page table GPU temp + CPU temp columns; CPU temperature on Home's live card and System list and as an optional first-run step; header spacing; distribution and worst-stutters cards share a height. Security: the elevated helper took Program Files from ProgramW6432/ProgramFiles environment variables, which any user program can set (HKCU\Environment) -> it would load PawnIOLib.dll / run a copy from a folder of the attacker's choosing with admin rights and no prompt; now HKLM ProgramFilesDir. Elevated setup result file opened create_new (no planted link in %TEMP%). schtasks/taskkill/powershell/explorer started by full Windows path (a bare name is looked up in the user-writable app folder first). Helper refuses a shared-memory block it did not create. Overlay window has only core permissions (dialog/updater/process for main only). Cover art must be JPEG/PNG/WebP. rusqlite 0.37 -> 0.43 for the bundled-SQLite CVE (RUSTSEC-2026-0459); cargo audit clean apart from 4 unmaintained transitive crates with no fix; npm audit 0. No secrets in git history; the updater key is unencrypted in %USERPROFILE%\.tauri.

Clean-install check (2026-12-09): fresh data folder -> welcome page (5 steps; was still saying 4), 25 games, capture Ready, CPU temperature step live, empty Home state. Uninstall from Windows Settings keeping data: app folder, Program Files helper, scheduled task, AUMID key, uninstall entry and Start-menu shortcut all gone; data folder kept. Reinstall: sessions, settings and notification name back, no welcome page; CPU temperature shows Set up (Optional).

1.0.1 (2026-12-10), from reviewing a 36-minute Resonance session: (1) the limit verdict used PresentMon's MsGPUTime, which runs from a frame's first to its last GPU work with idle gaps included and equals the frame time, so every second of every session read GPU-limited (Far Cry 4 at 24% GPU load too). Now MsGPUBusy (schema 10: samples.gpu_busy_ms, sessions.avg_gpu_busy_ms); CPU-limited also needs a thread at 90%+, because an in-game cap or Reflex sleeps inside MsCPUBusy; 1.0.0 sessions fall back to GPU load. (2) A display gap over 1 s while the game kept presenting (window covered, alt-tab) read as an 8.7 s stutter and dragged the 0.1% low from 15.9 to 10.6: such gaps now use the present interval; migration 10 repairs old sessions (previous second covered by presents) and re-scores lows/stutters. (3) Frames arriving after their second closed re-opened it: counted twice as loading (11 s vs 9 s) and overwrote the stored row; late frames are now dropped and logged, loading time recounted. (4) Chart axes round up to a labelled top (max 4 steps), titles carry units.

1.1.0 (2026-12-10): GPU readings on AMD and Intel (Windows counters, follow the game's GPU), games added by hand + "Track this as a game?", game version and Steam build per session (migration 11), before/after comparison on the game page, TLOU's crs-handler.exe ignored as a helper, seconds close after 3 s (late frames under CPU load). Details in the §13 backlog entries.

After 1.1.0 (2026-12-11), from the first sessions on 1.1.0: (1) Late frames were not CPU load on the game's side but seconds closing by the wall clock: a PresentMon/reader stall longer than the settle wait dropped every frame it held back (FH5 464 of 103,887, RE4 2005 556 of 5,079 = 11 %; the 3 s wait of 1.1.0 only moved the threshold). Measured with a new per-session "Frame timing" log line (arrival delay quantiles, longest gap between rows, where late frames fell): with every logical CPU busy, rows arrived up to 4.2 s late. Fix: a second closes once frames from 3 s later have arrived (`newest_at`), the clock only after 10 s without frames (`QUIET_MS`, paused/minimised). *Checked*: PresentMon suspended for 6 s mid-session -> rows up to 5.8 s late, 0 frames dropped, 0 false stutters (the old rule loses those seconds). (2) Limit verdict: a session held at a frame-rate ceiling (Stage Tour at 157 fps, GPU busy 73-80 % of the frame) read 38 % "mixed". `find_cap`: at least a fifth of rendering seconds (30+) within ±0.5 % of one rate, almost none above -> seconds at that rate are capped unless the GPU is full or the CPU rule applies first (so a CPU-bound plateau like TLOU's ~73 fps stays CPU-limited). *Checked* on a real database copy: Stage Tour 62 % -> 94 % capped (the rest are its hitch dips); FH5, Resonance and GTA IV keep their verdicts. 4 new tests.

1.2.0 (released 2026-12-11; also carries the two fixes above): (1) Session numbers are never reused: `start_session` takes max(MAX(id), setting `last_session_id`) + 1; databases from before seed the floor once from the highest "session N" in sessionscope.log(.old), since the user deletes sessions (96 was handed out twice). (2) "What's new" (see Polish). (3) Setup detection (`setup.rs`, migration 12 `session_setup` + `sessions.setup_scanned`): the game's main process modules (EnumProcessModulesEx) 15 s after start and every 60 s (DLSS often loads after the menu); by file name nvngx_dlss / dlssg / dlssd, libxess(_fg), amd_fidelityfx_*, ffx_fsr2/3, ue4ss, `*.addon*` (renodx-* -> "RenoDX x"), `*.asi`; by product name outside the Windows folder ReShade (renamed dxgi/d3d9/dinput8/ReShade.asi), REFramework, OptiScaler, Special K, DXVK. Items accumulate per session. Compare: "With / Without X" (scanned sessions only: older ones are on neither side) and "X <version>" when a game ran two or more versions. *Checked*: real game folders (Dead Space, Dying Light, GTA IV, Metro 2033, Control Resonant, Cyberpunk) classify as expected; a running test process with ReShade 6.8 beside it scans as "ReShade 6.8.0"; migration 12 on a real database copy; in the debug app on a real data copy: What's new shown once, next session numbered 110 (log floor), "Setup: ReShade 6.8.0" logged 5 s in, chip on the session page, before/after defaults to Without vs With ReShade. Found on the way: with ReShade in the game, PresentMon rows arrive up to ~9.6 s late (same exe without ReShade: 1.4 s) — the likely source of the 1.1.0 late frames in FH5 and RE4 2005 (both RenoDX); the 5c633de close rule keeps every frame (0 lost).

Hitch causes (1.2.0, item 2 of the 1.2 list): per-second `samples.process_read_mbps` (migration 13) from GetProcessIoCounters.ReadTransferCount of the game's main process (PROCESS_QUERY_LIMITED_INFORMATION is enough; counts reads served from the file cache too, which is still the game pulling assets). `analysis::hitches`: stuttering gameplay seconds within 3 s form a cluster, ranked by stutters then slowest frame, top 10 + total. Cause "reads" when the peak read rate from 2 s before to 1 s after is >= 10 MB/s, >= 3x and >= +10 MB/s over the session's median; otherwise "quiet"; unknown for sessions without read data. Replaces the "Worst stutters" seconds list. A CPU-thread rule was left out: the busiest-core reading is a 1 s average and misses the 50-300 ms compile spikes.

## 13. Backlog (after 1.0.1, planned 2026-12-10)

Ordered by priority. **1.1 candidates** are marked.

### Still unchecked
- **Done** (2026-12-10): GPU busy per frame and the verdict on a real 1.0.1 session: TLOU Part I, 34 min (session 88). GPU busy 7.5 ms of a 13.6 ms frame (GPU load 52%), CPU busy = frame time, busiest thread 100%, total CPU 95% (game 86%) -> CPU-limited 98% of gameplay seconds; the last 6 min at ~39 fps (CPU busy 25 ms) set the 1% low (27 fps) more than stutters. Two fixes from it: `crs-handler.exe` (the game's crash reporter, alive beside it) was offered as the session's process when the game closed and got frame capture -> helper list; PresentMon delivered 745 frames (0.6%) more than 1.5 s after their second closed while the CPU was saturated (50-130 in shorter runs) -> seconds now close after 3 s. Session 88 keeps the old exe name.
- RTSS OSD output inside RTSS's own on-screen display: verify, or drop the option (the overlay does not need RTSS).

### Tracking gaps
- **Done** (2026-12-10): Add a game by hand. Games -> Add a game picks an exe, a dialog suggests a name (folder name, skipping bin/Win64/Binaries/x64...), store `manual`, store_id = normalized exe path. Matched by that exact exe only, never by folder (an emulator folder's other tools are not the game); an exact exe beats a store game's folder. Kept by library scans while the exe exists (uninstalled when it is gone). Renamable on the game page (pencil, manual games only). Badge "Added".
- **Done** (2026-12-10): "Track this as a game?" (candidates.rs). While no game is logged, the foreground window is checked each second: covers its monitor, process not in the library (ignored games included), not a helper, not under Windows or WindowsApps, not a known non-game (browsers, players, launchers, Office, OBS, Discord...). After 30 s in front with the process's 3D engine averaging >= 5% (per-process `GPU Engine` counters; leaves out full-screen video) it is offered once per run: Home card (editable name, Track it / Not a game / close = ask after a restart) plus a Windows notification. Not a game is remembered (setting `not_games`; adding the exe later takes it back). *Checked* in the app (debug copy, test data): citron.exe added by hand -> logged, citron-cmd.exe in the same folder not; a full-screen D3D11 window from E:\ss-check\unknown\Mystery Game\Binaries\Win64 -> prompt after 30 s named "Mystery Game", Track it -> next run logged with frames (157 fps, Independent Flip). 6 new tests.
- Ignore/hide made easy to reach from the Games page (the `ignored` flag exists) for launchers and tools that slip through.

### Analysis
- **Done** (2026-12-10): Before/after comparison (compare.rs, GroupCompare.jsx; game page, from two sessions with frame data). Groups: tagged X / without X, game version, Steam build, GPU driver (the last three once there are two values). Average FPS and per-frame times weighted by gameplay time (loading left out); 1% / 0.1% lows and p99 from the sessions' merged frame-time histograms (the group's real lows, not an average of lows); stutters per hour; verdict over every gameplay second; max VRAM. Default pair: the most-used tag against the rest, else the last two versions/builds/drivers. Note under 5 min of play on either side. *Checked*: on a copy of the real database (TLOU sessions 90+91 tagged as a test group), the untagged side reproduces session 88 exactly (69.3 fps, 1% low 27.3, CPU 98%); panel seen in the app; 1 new test with hand-computed pooled lows.
- **Done** (2026-12-10): Game version per session (version.rs, migration 11: `sessions.game_version`, `game_build`). The exe's version resource (ProductVersion, else FileVersion, else the fixed numbers), leaving out engine versions (Unreal "++UE4+Release", Unity "6000.3.19f1" / year-like first numbers) and defaults (0.0.0.0, 1.0.0.0); for Steam games also `buildid` from appmanifest_<appid>.acf, which changes with every update even when the exe version does not. Read at session start and again when the game's process changes (launcher -> game; a later process without one keeps the earlier value). Shown in the session header ("v1.3.0.0 · build 25654554") and exported (game_version, steam_build). The driver version was already stored. *Checked*: on the installed games played so far, GTA IV 1.0.0.69 / build 14009960, Resonance 1.3.0.0 / 25654554, RE4 1.0.0RELEASE_DEV.0 / 10112090, Stage Tour (Unity) build only; migration on a copy of the real database; 4 new tests.
- Settings snapshot where PresentMon exposes it: frame generation in use (FrameType), upscaler if detectable.
- Per-game trends over time: 1% low and stutters/h by date, not only by session.

### Hardware coverage
- **Done** (2026-12-10): GPU readings for every vendor and the GPU the game uses. `gpu.rs`: adapters from D3DKMTEnumAdapters2 (software devices left out; name, 4-part driver version, PCI bus, dedicated memory), load from the `GPU Engine` counters (per engine summed over processes, busiest engine = adapter load, as Task Manager), VRAM from `GPU Adapter Memory` (integrated GPUs add Shared Usage: a test load on the Radeon showed 4 MB dedicated vs 524 MB real), temperature / fan / memory clock from D3DKMTQueryAdapterInfo(ADAPTERPERFDATA). The game's adapter = the one its processes keep busiest (sticky while idle, forgotten when other games run); on a PC with several GPUs the GPU columns stay empty until the game has drawn something (the first in-app run mixed 5080 power/VRAM into a Radeon session's first seconds); NVIDIA adapters are read through NVML matched by PCI bus, all others through Windows. Sessions record the GPU actually used (`GPU in use` log line, session gpu_name follows). Settings -> Tracking -> GPU readings lists each GPU and its source; Home, session page and overlay hide power/clock when the source has none. *Checked* on this PC with a D3D11 load tool (E:\ss-check\gpuload, `follows_the_games_gpu` ignored test): load on the Radeon iGPU -> AMD Radeon(TM) Graphics via Windows, 98-100% load, 52 °C, 524 MB; load on the 5080 -> NVML with every field. In the app (debug copy, test data, the load tool as a library-folder game on the Radeon): log "GPU in use: AMD Radeon(TM) Graphics (Windows)", session 20 recorded that GPU and driver, 99% average load, 53 °C, 524 MB, no power/clock; first second empty; Home showed 5 tiles with the GPU name, Settings listed both GPUs. *Not yet:* a real game on the Radeon (the load tool presents no frames), Intel hardware.
- AMD ADLX for core clock, power and throttling on AMD (testable on the Radeon iGPU); Intel IGCL needs Arc hardware.
- HWiNFO shared-memory fallback for CPU temperature, for PCs without the PawnIO setup.

### Polish and distribution
- Code signing to remove the SmartScreen warning (costs money; only matters for other users).
- ~~"What's new" after an update~~ — done for 1.2.0: notes live in `CHANGELOG.md` (one `## <version>` section each), built into the app (`whats_new.rs`) and copied into `latest.json` / `release\v<ver>\notes.md` by `build.ps1 -Release`. Shown once after an update (setting `whats_new_seen`); a fresh install marks it seen at setup; Settings → About → What's new shows it again. A test fails when the running version has no section.
- Long-term database size: measure growth over months of per-second timelines; review retention defaults (both default to Forever). Held for the release after 1.2.0 (user, 2026-12-11).

### Later (v2)
- GameAtlas reads the SessionScope DB and shows performance on its game pages.
- Elevated service + unelevated UI split, replacing the sensors helper and the Performance Log Users setup; only if the current setup causes friction.
