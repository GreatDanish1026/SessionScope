# Changelog

SessionScope shows the newest section once after it updates itself (Settings → About → What's new shows it again). Each section is also the release's notes on GitHub.

## 2.1.0

- **DXVK for older games (experimental, Windows):** some DirectX 9 and 11 games drop in busy scenes while the graphics card has room to spare. DXVK runs them on Vulkan, which can lift those moments: Resident Evil 6's benchmark had 45% better 1% lows, though its average was 5% lower. BioShock Infinite, limited by the graphics card, got 31% slower. So it is off by default and offered per game under Experiments, with a hint from your own sessions on whether it is likely to help and a verdict on the slowest 1% of frames after you have played with it.
- **Your game's files stay as they are:** DXVK is added next to them, never over them, and Undo takes out exactly what was added. SessionScope won't add it to games with known anti-cheat, ReShade or another mod in the same place, or to 32-bit games limited to 2 GB of memory.
- **Very fast games record correctly on Windows:** at several hundred fps, frames could go missing, which showed up as a far lower frame rate and stutters that never happened (GTA IV without a frame cap lost about 40% of its frames). If frames are ever lost again, the session's page says its numbers are unreliable. Sessions already recorded that way can't be repaired.
- **Fewer false stutters when the frame rate drops:** going from 157 fps to a steady 33 fps, as in a menu or cutscene, counted every frame for a second as a stutter. A lower frame rate that lasts is no longer a stutter; freezes and uneven frames still are. Sessions you already have are corrected once where it is clear.
- **Games with an HDR mod:** some mods show each frame a second time in a window of their own. SessionScope now measures the one on your screen; the hidden one gave stutters and low 1% lows that weren't there.
- **Worst hitches no longer blame loading data too easily:** a burst of reads counts only when it came before the stutter and smooth play seldom has one, and it is worded as the hint it is.

## 2.0.0

- **SessionScope on Linux (new):** an AppImage for 64-bit Linux, tested on Bazzite (Fedora, KDE Plasma on Wayland) with an NVIDIA card. It finds your Steam games, notices when one starts (Proton games too, matched by their Steam app id), records the session and shows the same summaries, trends and comparisons as on Windows. It runs in the tray, can start at login, sends desktop notifications and keeps itself up to date like the Windows version.
- **Frames and overlay through a Vulkan layer:** on Linux SessionScope records frames with a small Vulkan layer that it sets up for your account, with no root needed. Turn it on per game with the Steam launch option `SESSIONSCOPE_LAYER=1 %command%`; a game started without it is named in the log and on its page, with the option to add. It works for Proton games (DirectX 11 and 12 through DXVK and VKD3D-Proton) and native Vulkan games. The same layer draws the overlay inside the game, in SDR and HDR (HDR10 and scRGB), next to MangoHud if you use it. Tested with Resonance, The Sinking City 2, Cyberpunk 2077, Batman: Arkham Knight, Red Dead Redemption and STAGE TOUR.
- **Linux readings:** NVIDIA cards through the driver (load, clocks, temperature, power, VRAM); AMD and Intel graphics through the kernel's driver (load, clock, temperature, and for AMD memory use, and power on a graphics card but not on a processor's built-in graphics); CPU temperature from the kernel's sensors with no setup. On a PC with several GPUs the readings follow the one the game draws on. The overlay hotkey is set in your desktop's shortcut settings (Settings → Change in System Settings).
- **PC checks on Linux:** the CPU's power profile and frequency driver, SMT, GameMode, NTSync, the Proton each game ran on, the memory map limit, the kernel's split lock slowdown, Vulkan layers that load into every game, Resizable BAR, memory speed and the drives your recent games are on (hard disks, nearly full drives, NTFS). Each session also records SMT, GameMode, its Proton version, NTSync and Wine's display driver, so a game's Compare can set GE-Proton against Proton, say.
- **Not on Linux (yet):** stores other than Steam, NVIDIA driver settings, RTSS, PC latency and DLSS Frame Generation counting.
- **Fixed on Linux:** Settings' links, "Open data folder" and "Show log file" open again.
- **Loading left out of the stats:** loading that freezes the game while the graphics card sits idle and the game reads from disk in bulk no longer counts as stutter or pulls down the 1% low. Freezes during play stay in, even in light games where the graphics card is mostly idle. Sessions you already have are re-scored once.
- **Sessions end when the game quits:** a launcher that keeps helper programs running after its game has closed (Rockstar's, for one) no longer keeps the session going, and the session is stored under the game.
- **The overlay's graph shows 5 seconds:** at any frame rate, so a spike stays in view for 5 seconds (it was the last 180 frames, half a second at 360 fps).
- **Sharper covers:** cover art downloads at twice the resolution when downloads are allowed; saved covers are replaced once.
- **Overlay fixes:** sharp spikes in the graph no longer show dark tips above and below the line.

## 1.6.0

- **PC checks (new page):** Windows, BIOS and driver settings with a measurable effect on games, read without changing anything: Memory Integrity, SMT, hardware-accelerated GPU scheduling, Game Mode, Xbox Game Bar background recording, optimizations for windowed games (and which of your games still showed frames the slower copying way), power plan, Resizable BAR, the NVIDIA shader cache size, memory speed (XMP / EXPO) and the drives your games are on. Each says what it does, the trade-off, and opens the right Windows page. The one thing it can do itself is set the NVIDIA shader cache to unlimited.
- **NVIDIA driver settings per game, without the NVIDIA app:** a game's page has the NVIDIA app's per-game settings: max frame rate, vertical sync, low latency mode, preferred refresh rate, power management mode, DLSS overrides (Super Resolution model and mode, Ray Reconstruction model, Multi Frame Generation fixed 2x to 6x or dynamic with its target frame rate) and Resizable BAR. Each shows what applies by default (global or NVIDIA's own for the game) and can be set or put back to default directly. They are saved in the game's NVIDIA driver profile, the same place the NVIDIA app uses. Games NVIDIA made a profile for need administrator rights to change, so Windows asks first; other games get a "SessionScope: <game>" profile without asking.
- **Experiments:** try one change on a game for a few sessions (Memory Integrity, SMT, a driver frame cap or Resizable BAR) and get a verdict: after 20 minutes of play on each side, SessionScope compares the sessions with and without it and only calls it better or worse when the difference is bigger than your sessions vary on their own. Frame caps are judged on smoothness. Driver changes can be kept or undone with one click.
- **PC state per session:** every session records Memory Integrity, SMT and the game's driver frame cap and Resizable BAR, and before and after can compare sessions by them.

## 1.5.0

- **Overlay inside the game (optional, per game):** games in exclusive fullscreen hide every other window, so the overlay could not show there. A game's page now has an "Overlay inside the game" switch: with it on, SessionScope draws the same overlay in the game's own frames (DirectX 11 and 12, 64-bit games). It loads once the game shows its first frames, looks and sizes like the regular overlay, and follows the same settings and hotkey. The card says whether it is drawing and why not when it can't. The see-through window stays the default for every other game.
- **Games with anti-cheat are left alone:** drawing inside a game means loading into it, which anti-cheat can treat as cheating. The switch is turned off for games with Easy Anti-Cheat, BattlEye, EA anti-cheat, Vanguard and other known anti-cheat, found in the game's folder or its running process, and the card says which one.
- **HDR:** in HDR games the in-game overlay keeps its colours and brightness, matched to Windows' SDR content brightness, and follows the game when it switches HDR on or off.
- **Works with frame generation:** checked with DLSS Frame Generation in Resonance: the overlay stays steady on generated frames and frame generation keeps its full gain.
- **Hotkey taken back:** when another copy of SessionScope held the overlay hotkey, this one now takes it as soon as it is free instead of going without until a restart.

## 1.4.0

- **Latency:** sessions record PC latency, from input to the frame on screen, in games that fully support NVIDIA Reflex or Intel XeLL latency reporting (Resonance does; some games with Reflex don't answer the measurement and show none), and how long a keyboard or mouse input takes to reach the screen (controllers can't be measured). The session page charts both with their gameplay averages, and before and after compares them.
- **Trends:** the game page shows FPS, stutters per hour or latency over time, per session or per day, with a dashed line wherever the game version, the GPU driver or the game's setup (DLSS version, mods) changed. Hover the line to see what changed.
- **Ignore from the covers:** every cover on the Games page has an Ignore button for launchers and tools that were picked up as games, with Undo right after.
- **Fixed:** in 1.3.0 a game's page went blank when it had two or more sessions with frame data.

## 1.3.0

- **DLSS Frame Generation counted:** PresentMon shows DLSS-generated frames as ordinary ones, so sessions with it on reported the frame rate on screen as if the game rendered all of it. SessionScope now recognises the generated frames by how they are handed over and shows what the game itself rendered: in the stats ("72 fps · 36 fps rendered"), as a second line on the FPS chart, and in the limit verdict, which now judges the game's own frames. Applies to new sessions.
- **Frame generation on vs off:** before and after can compare sessions with frame generation against sessions without it, with what the game rendered next to what reached the screen, so you can see what frame generation costs in real frames.
- **Game restarts on the timeline:** when a game closes and comes back within the same session (directly or through its launcher), the timeline marks the moment. Restarts in sessions already recorded are read from SessionScope's log.
- **Delay from frame generation:** the Frame generation tile shows how much later what you do reaches the screen because each game frame is held back for the generated one (half a game frame at 2x), and before and after compares it with frame generation off.
- **VRAM nearly full:** a session that spent 30 seconds or more with the graphics card's memory 95 % full says so, with how many of its stutters came in that time and what to do about it.
- **A smaller database:** readings that never needed decimals (MB, watts, °C, CPU %) are stored as whole numbers: about 45 % less space, roughly 0.5 MB per hour played. Existing data is converted once at the first start, and deleting sessions now gives the space back. Settings shows how fast the database grows.
- **Clearer update notes:** when an update is ready, Settings lists what it brings, with the full notes one click away.
- **Fits smaller windows:** session pages no longer get cut off on the right when the window is narrower than about 1,270 pixels; the charts shrink with it.
- **Easier with a keyboard and screen reader:** keyboard focus is always visible, and every switch, list and slider says what it is for.
- **Tidier lists:** stutter counts stay on one line, games without cover art get a readable letter tile at every size, long names show in full on hover, and Home and Games count games the same way.
- **Safer CPU temperature setup:** the one-time setup that runs with administrator rights now uses only files built into SessionScope itself, so nothing else on the PC can slip a file in while it runs. The overlay window can only report its own size and receive updates.
- **Start with Windows stays put:** starting another copy of SessionScope (a portable or test copy) no longer moves "Start with Windows" to that copy. It only follows SessionScope when the copy it pointed to is gone.
- **Menus and idle time left out:** a title screen, pause menu or a game left idle keeps rendering at a flat rate with the GPU nearly idle. Those stretches (30 s or more, much lighter than the rest of the session) now count like loading screens: shaded on the timeline and left out of the average, lows, stutters and limit verdict. One 40-minute session with 20 minutes in a menu read 71 fps; its play ran at 83. Sessions already recorded are checked once after the update.
- **CPU and GPU both at the limit:** when the CPU and the GPU were both busy for the whole frame, the verdict now says so instead of "GPU-limited". When one is clearly busier, the other was waiting on it, and that one is the limit; a GPU at 97 % load or more is always the limit.
- **Hitch causes stutter by stutter:** each stutter is checked for a burst of data read around its own moment, and a hitch reads "Reading data" only when half or more of its stutters had one. Long hitches nearly always held a burst somewhere, so they all read "Reading data" before. The table shows how many stutters came with a burst.

## 1.2.0

- **Your setup, recorded:** each session lists the upscalers, frame generation and mods the game loaded: DLSS (with Frame Generation and Ray Reconstruction), FSR, XeSS, ReShade and its add-ons, RenoDX, REFramework, UE4SS, OptiScaler, Special K and ASI mods, with their versions. SessionScope reads them from the game's own DLLs, nothing to set up. They show on the session page, in exports, and as groups in before and after: "With ReShade" against "Without ReShade", or DLSS 310.2 against 310.4.
- **Why it hitched:** the session page lists the worst hitches (stutters close together) with their times, and says whether the game was reading data at that moment (asset streaming) or not (more likely shader compiling or the game's own work). A new timeline chart shows how much data the game read each second.
- **No more lost frames:** when PresentMon's output was held up for a few seconds, the frames it delivered late were left out: up to 15% of a short session in some games. ReShade in a game (and so RenoDX) holds that output back by up to 10 s; a busy CPU can too. Seconds now wait for their frames. Each session's log entry says how late frames arrived.
- **Frame caps recognised:** a session held at a frame-rate cap (a limiter, V-Sync or Reflex) now reads "held by a frame cap" for the time it sat at the cap, even when the GPU was busy most of the frame. Before, much of that time read "mixed".
- **Overlay memory totals:** VRAM and RAM read "used / total" (for example 3.6 / 16 GB).
- **Session numbers stay unique:** numbers of deleted sessions are no longer handed out again, so the log always means one session.
- **What's new:** this note, once after each update.

## 1.1.0

- **AMD and Intel GPUs:** GPU load, VRAM and (where Windows reports them) temperature, fan and memory clock now come from Windows itself on any GPU, not only NVIDIA. On PCs with two GPUs (for example a Ryzen with integrated graphics plus a graphics card), the readings follow the GPU the game runs on. Settings shows which source each GPU uses.
- **Add a game by hand:** Games → Add a game, pick its .exe. For emulators and games no store knows about. Only that exact .exe is tracked, not other tools in the same folder.
- **"Track this as a game?":** when an app SessionScope doesn't know runs full screen and keeps the GPU busy for 30 seconds, it offers to track it (Home card and a notification). Full-screen video, browsers, players and launchers are never offered. "Not a game" is remembered.
- **Game version per session:** each new session records the game's version and, for Steam games, its build number, next to the GPU driver. Shown on the session page and in exports.
- **Before and after:** the game page compares two groups of sessions: tagged against untagged (for example "RenoDX on"), or one game version, Steam build or driver against another. The group's own lows (all its frames together), stutters per hour, CPU and GPU time per frame and the main limit, side by side.
- **Fixes:** The Last of Us Part I's crash reporter (crs-handler.exe) is no longer taken for the game.

## 1.0.1

- **Limit verdict:** it said "GPU-limited" for every session. It now uses the time the GPU actually worked on each frame, and recognises frame caps, V-Sync and Reflex. A CPU limit also needs a CPU thread working flat out.
- **Off-screen time:** when the game kept rendering but was not on screen (another window over it, alt-tab), the gap could show as a stutter of many seconds and drag the 0.1% low down. It no longer counts.
- **Loading time:** the session page shows the same loading time everywhere.
- **Charts:** axes label their top value, and titles show units.

## 1.0.0

- First release: automatic sessions for Steam, Epic, GOG, EA, Ubisoft and Xbox games; FPS, lows, stutters and frame times from PresentMon; GPU and CPU readings; in-game overlay; session pages with timelines, comparison, notes and tags; export; updates from GitHub.
