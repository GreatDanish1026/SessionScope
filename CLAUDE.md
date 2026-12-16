# SessionScope: notes for Claude

SessionScope is a game performance tracker: it notices when a game starts, records the session (frame times, CPU, GPU, temperatures, memory) and shows summaries, trends and comparisons per game. Tauri 2 + React 18 + Vite 6 + Tailwind 4, Rust core with SQLite. The Windows app is released (1.6.0); the README describes what it does.

This branch, `linux`, is the start of a Linux version. The maintainer dual-boots Windows 11 and **Bazzite** (Fedora Atomic, KDE Plasma on Wayland, NVIDIA RTX 5080) and plays in **desktop mode**. Gamescope / Game Mode comes later, if at all.

## Working rules

- Commits are authored as **GreatDanish** (`git -c user.name="GreatDanish" commit ...`), never under a real name, and end with a `Co-Authored-By:` line for Claude. Packages and credits also say GreatDanish.
- Ask before pushing, tagging, publishing a release or anything else that leaves this machine. Committing locally is fine when asked.
- The updater signing key (`~/.tauri/sessionscope.key` on Windows) never goes in the repository.
- Only stop processes Claude started itself, by pid. Ask the maintainer to close their own apps and games.
- Don't run `cargo fmt` over the crate (it reformats everything) or prettier over `src/pages/SessionPage.jsx`. Format only new files, and only if needed: `rustfmt --edition 2021 --config max_width=120 <file>`.
- The overlay must not depend on RTSS or MangoHud. They may sit next to it, nothing more.
- Show the maintainer results from real runs (logs, readings) rather than assuming code works. They test games themselves and report back.
- End a turn with one question only when the next decision is theirs.

## Linux plan (agreed 2026-12-16)

About half the Rust code is already platform-neutral: `analysis`, `db`, `framestats`, `compare`, `experiments`, `games`/`matcher`, `monitor`, `idle`, `export`, `retention`. The React frontend runs as it is in Tauri on Linux (WebKitGTK). What has to be replaced is the OS layer.

**Frame capture and overlay: a Vulkan layer** (`linux-layer/`). Linux has no PresentMon, and Wayland won't let a separate window float over a game. A Vulkan layer is loaded into the game the way MangoHud is. Proton runs DX11 and DX12 games on Vulkan (DXVK, VKD3D-Proton), so one layer covers Proton and native Vulkan games. It records present times now; later it draws the overlay too, by porting the ImGui drawing code from `overlay-hook/` (the Windows in-game module) to ImGui's Vulkan backend.

Order of work:

1. **Layer prototype: present timing only.** Done and tested on Bazzite with a Proton DX12 game (see below).
2. **Platform split in the Rust crate.** Move the Windows-specific modules behind one platform module with `cfg(target_os)`, with no change in behaviour on Windows. The Windows-specific ones are `capture` / `presentmon`, `procs`, `telemetry`, `gpu` (partly), `sensors`, `system`, `overlay`, `ingame`, `pccheck`, `nvdrs` / `gamedriver`, `rtss`, `shell`, `setup`, `notify`, `version`.
   - **Done (2026-12-16), checked on Windows the same day** (commit 6a1dcd9): MSVC build with no warnings, 110 tests pass (as in 1.6.0), the read-only live tests pass (PC checks, NVML and RAM totals, GPU following, driver settings, module scan, game versions), and the debug app starts and logs the same as 1.6.0. The PC checks, Settings and NVIDIA driver settings pages work, and closing to the tray works. The Windows config merged with `tauri.windows.conf.json` is identical to 1.6.0's, and an unsigned NSIS build bundles the same files as the 1.6.0 installer. `src/platform/{windows,linux}/<area>.rs`, chosen in `platform/mod.rs`. Areas: `procs`, `system`, `version`, `notify`, `autostart`, `gpu`, `cpu`, `nvml`, `rtss`, `pccheck`, `window`, `ingame`, `sensors`, `nvdrs`. Windows code moved verbatim. The old modules keep their types and shared logic and re-export the platform items, so callers are unchanged. The Linux files are stand-ins that the step 3 back ends replace.
   - Left in place on purpose: the store scanners in `library/` (a store's code stays together; EA and Ubisoft return nothing on Linux), and the ungated Windows-only code in `capture` / `presentmon` (PresentMon) and in `sensors` (PawnIO setup, scheduled task). Both get replaced when their Linux back ends arrive. Only live-hardware tests still carry `cfg(windows)`.
   - `tauri.conf.json` holds what is shared. `tauri.windows.conf.json` (NSIS, bundled PresentMon, overlay DLL, PawnIO) and `tauri.linux.conf.json` (AppImage) are merged on top by Tauri.
   - The Linux build runs (welcome screen under WebKitGTK, tray icon). Linux `cargo test` after step 4 part 1: 122 pass, none fail.
   - Checking the Windows side from Linux: `cargo check --tests --target x86_64-pc-windows-gnu` (in ssdev: `rustup target add x86_64-pc-windows-gnu`, `mingw64-gcc`). The MSVC target can't build ring / aws-lc here. tauri-build needs `resources/tools/SessionScopeOverlay.dll` to exist (gitignored, built by build.ps1); an empty placeholder is enough for a check.
3. **Linux back ends:**
   - processes from `/proc`: Proton games run as Wine processes, so match them by `SteamAppId` in `/proc/<pid>/environ` and by argv[0], which is the Windows exe path
   - game library from Steam's `libraryfolders.vdf` and app manifests, plus Heroic and Lutris
   - NVML loaded with dlopen for NVIDIA readings
   - amdgpu sysfs for AMD readings
   - CPU temperature from hwmon (`k10temp` / `coretemp`, no root needed)
   - CPU, memory and I/O from `/proc`
   - notifications, a tray icon, and autostart through a `.desktop` file in `~/.config/autostart`

   The app reads the layer's shared memory in place of PresentMon.

   **Part 1 done (2026-12-16): matching.** Paths are split on both separators where they may be Windows paths on Linux (`library::path_parts`, `file_name_any`, `split_ext`). `Matcher::match_launched(exe, path, steam_app_id)` checks the SteamAppId first: the Steam game with that id, if the process is a Windows exe that is not part of Wine/Proton (`WINE_PROCESSES`, plus the helper list) or a native program inside the game's folder; else nothing (reaper, pressure-vessel, wineserver carry the id too). Without an id: exact exe, folder, then the unique exe name (argv0's file name). `exe` may be a full argv0 in either style. Manual games check their exe through the remembered real-case path, since the key is lower-case.

   **Part 2 done (2026-12-16): processes from /proc** (`platform/linux/procs.rs`). The exe name is argv0's file name when argv0 is a Windows `.exe` (Wine), else `/proc/<pid>/exe`'s name, else `comm`. A Wine process changes its name from `wine-preloader` to its exe, and the monitor resolves a pid again when its name changes. `image_path` translates a Wine argv0 through `$WINEPREFIX/dosdevices/<drive>:`, looking up any part it can't find as written without regard to case. If that fails it returns None, never Wine's loader. `steam_app_id` comes from `environ` (None on Windows); the monitor calls `match_launched`. Wine's own programs are known by their path (`drive_c/windows/`, Proton's `files/lib/wine`, `files/share/wine`) and by name when there is no path. Memory is VmRSS, CPU is utime+stime in ticks of 1/100 s, reads are `rchar` from `io`, modules come from `maps`. Live check: `SS_WATCH_SECS=600 cargo test watch_games -- --ignored --nocapture` runs the monitor's matching and tracker against `~/.local/share/Steam` and prints what it sees (run the test binary on the host).
   - Tested with Resonance (Proton-GE): pressure-vessel, reaper, python, wineserver, wineboot, services, winedevice, plugplay, svchost, steam.exe, lsass, explorer, rpcss, tabtip and xalia all carry `SteamAppId=2713000` and are left out. Only `Resonance.exe` (`.../steamapps/common/Resonance A Plague Tale Legacy/Resonance.exe`, 4.4 GB resident) matched. The session started 11 s after the first sighting and ended 10 s after quitting. `environ`, `io` and `maps` of processes in the container are readable from the host.

   **Part 3 done (2026-12-16): Steam library.** `steam::steam_root` on Linux tries `~/.steam/root`, `~/.local/share/Steam`, `~/.steam/steam` and the Flatpak client's folders, and resolves links. Library paths from `libraryfolders.vdf` are resolved too: on Bazzite `/home` links to `/var/home`, and the vdf lists the home library both ways. Install folders are therefore stored as `/var/home/...`, which is how the kernel reports game paths. `steam::scan_from(root)` scans the libraries of a given root. A library on a drive that isn't mounted is skipped, as a missing folder was before. The art code needed no change: Linux Steam's `appcache/librarycache/<appid>/<hash>/` layout is the one it already searched. The cached cover is the 300x450 `library_capsule.jpg`.
   - First debug-app run: `Library scan: 4 games in 1 ms (steam 4)`, `Artwork: found art for 3 game(s)` (Resonance, STAGE TOUR, The Sinking City 2; Lossless Scaling is ignored by default and gets no art). Proton, the Linux runtimes and Steamworks Common are left out by name. With art downloads on, covers come from the store at 600x900 (`_2x`) before the cache. Covers saved earlier were upgraded once (setting `art_covers_2x`).

   **Part 4 done (2026-12-16): frame capture from the layer** (`platform/linux/capture.rs`; `capture.rs` re-exports `platform::capture::{source, Capture, Source}`, and the PresentMon `Capture` moved verbatim to `platform/windows/capture.rs`). `source()` on Linux checks that `sessionscope_layer.json` is installed. A reader thread per game polls `/dev/shm` every 100 ms and attaches to blocks whose argv0 or exe file name is one of the game's exe names (as PresentMon's `--process_name`). Frames presented before the capture started are skipped, so a restarted capture doesn't count them twice. Each present becomes a `framestats::Frame` with only `frame_ms` (the interval on its swap chain) and present mode `Vulkan: FIFO` and the like. `displayed_ms` is None, so `SessionFrames` paces by present intervals and `frames_displayed` is 0. `SessionFrames::new_stream_with_offset` maps CLOCK_MONOTONIC to wall time exactly. A block whose pid is gone is dropped and removed after 3 s without frames; that cleans up after a game killed without running its destructors, which happens with Proton and with `timeout`. lsfg-vk shows up as setup item `lsfg-vk frame generation` (`liblsfg-vk.so` in `maps`), with a log line saying its frames count as presents. On Linux the desktop overlay window is not created (`platform::window::OVERLAY_WINDOW`): tao panicked making it click-through. Live check: `cargo test live_capture -- --ignored --nocapture` with a Vulkan program running with the layer (`SS_EXE`, default vkcube).
   - vkcube: 165 fps FIFO, matching the layer log. Resonance, session 1 (120 s, the app restarted mid-game): 19,501 frames, avg 163.8, 1% low 47.2, 86 stutters, `Vulkan: FIFO`, setup DLSS / DLSS FG / DLSS RR / FSR upscaler (by DLL name, no versions yet). Each second matches the layer's 10-second log within 1-2 fps.
   - **The debug app must run on the host** (`cd src-tauri && ./target/debug/sessionscope`, built in ssdev; Bazzite has WebKitGTK 4.1). Inside the container, `/proc/<pid>/environ` and `exe` of host processes are "Permission denied" (rootless podman user namespace), so no game is matched.

   **Part 5 done (2026-12-16): hardware readings.** `platform/linux/nvml.rs` follows the Windows NVML code, but opens `libnvidia-ml.so.1` with `dlopen`. With no adapters listed on Linux, `Telemetry::choose` takes NVML's device with the most memory. `platform/linux/cpu.rs` takes per-core load from `/proc/stat` (idle includes iowait), RAM used as MemTotal - MemAvailable, the total as MemTotal, and the name from `/proc/cpuinfo`. `platform/linux/sensors.rs` reads hwmon: `k10temp` or `zenpower` (Tdie, else Tctl, plus Tccd*) or `coretemp` (Package id 0), with no setup. `get_cpu_temp_status` reports it as set up with `needsSetup: false`, so Settings hides Set up / Remove. `capture_rights` on Linux is `vulkan-layer` once the layer's manifest is installed; Home and Settings word it that way. `gpu::reads_this_machine` is Windows only (the DXGI adapter list); Linux lists no adapters until the amdgpu / DRM back end.
   - Readings on Bazzite: RTX 5080 through NVML (driver 620.85.02), k10temp Tctl and Tccd1, Ryzen 7 7800X3D (SMT off: 8 CPUs), 30.2 GB RAM. In Resonance: GPU 98 %, 2.8 GHz, 63 °C, 309 W, 7.9 GB VRAM; the game used 3.9 GB of RAM and read 290-400 MB/s while loading.
4. **Overlay drawn by the layer.** Plan (agreed 2026-12-16): (1) figures to the layer, (2) drawing in Vulkan (a rectangle first), (3) `draw.cpp` shared by the DLL and the layer, with an embedded open-licence font, (4) HDR swapchains, (5) hotkey through the XDG GlobalShortcuts portal (Tauri's global shortcut doesn't work on Wayland) and Linux wording in Settings, (6) tests in vkcube, Resonance, a DXVK and a native Vulkan game, with and without MangoHud.

   **Part 1 done (2026-12-16): figures to the layer.** The app writes the same `ingame::Block` as on Windows to `/dev/shm/sessionscope-overlay-<pid>` (`platform/linux/ingame.rs`: `shm_open`, removed when the app stops following the game; blocks of gone pids are swept when a new one is made). `overlay-hook/src/shared.h` is the one layout for both: `log_dir` is `char16_t` off Windows, so the block stays 1512 bytes. On Linux every followed game gets the block (`platform::window::IN_GAME_ALWAYS`: the launch option is the per-game choice) and `visible` is just "overlay on", since Wayland doesn't say which window is in front. `ingame::load` replaces the DLL injection with a check that the layer's frame block exists (else "start it with SESSIONSCOPE_LAYER=1"); for a game with anti-cheat in its folder the block is removed once that is found (when its first frames come). The layer opens the block once a second while it has none, or when the figures stop changing for 3 s (a new block under the same name), reads it with the sequence lock, sets `dll_state` 1 and `dll_api` 1 (Vulkan; the app's status says "Drawing inside the game (Vulkan)" once drawing), and logs the figures with each 10 s summary. Live check: `cargo test live_overlay_block -- --ignored --nocapture` with vkcube running with the layer.
   - vkcube: the layer opened the block within 2 s, logged the test's figures (visible/hidden flipping every 10 s, 180 graph frames, "power limited") and closed it 2 s after the test removed it. Resonance through the app: "In-game overlay loaded into Resonance.exe" once frames came, and the layer logged live figures (108 fps, 1% low 44, GPU 95 % 298 W, VRAM 7.9 / 16.3 GB). An app killed and restarted mid-game reused the leftover block; the layer kept reading it.

   **Part 2 done (2026-12-16): drawing in Vulkan** (`linux-layer/src/render.cpp`). The layer adds `COLOR_ATTACHMENT` to the swapchain's image usage (the only change it makes to what the game asks for), records which family each queue comes from (`vkGetDeviceQueue`/`2`), and per swapchain makes a render pass that keeps the picture (load/store, `PRESENT_SRC` in and out) and per image a view, framebuffer, command buffer (given the loader's dispatch data through `vkSetDeviceLoaderData`), fence and semaphore. On a present while the overlay is shown it records into the presented image, submits on the presenting queue waiting on the game's semaphores, and the present waits on the layer's semaphore instead; the present itself is called outside the layer's lock. Skipped (logged once): presents of several swapchains at once, a queue it didn't see created, a family that can't draw. For now it draws a plain rectangle in the corner the settings give, cleared with `vkCmdClearAttachments` (no shaders yet). Shown only while the block says visible and was written in the last 3 s. The layer reports `dll_state` 3 (drawing) and counts `dll_frames`. `SESSIONSCOPE_OVERLAY_TEST=1` draws without the app, `=blink` switches every second.
   - vkcube: `#5aaeff` exactly on screen while shown, vkcube's grey while hidden, 165 fps held with no drawing, constant drawing, blinking and the app's on/off test, clean exit. One early run froze vkcube after about 1,100 presents (window in front, vkcube waiting on Wayland); four repeats and the blink test didn't reproduce it. Resonance (vkd3d-proton, 3834x2128, format 44) through the app: rectangle drawn from 13:14:09 until exit, menus at 280-480 fps as before, no errors, clean shutdown; the maintainer saw no issues.
   - Screenshots for checking: `spectacle -b -n -f -o <file>.png` (KDE).
5. **Packaging** as an AppImage (Bazzite's system image is read-only; Tauri's updater supports AppImage).

Not coming to Linux: NVIDIA driver settings (NVAPI DRS), the Windows PC checks (Linux ones such as CPU governor, GameMode and Proton version can come later), RTSS, PC latency and DLSS frame generation counting (both come from PresentMon), and the Windows-only parts of the limit verdict. The layer could measure GPU time with timestamp queries later.

## The layer (`linux-layer/`)

- `src/layer.cpp` intercepts instance and device creation, swapchain create and destroy, and `vkQueuePresentKHR`, and passes everything straight on.
  - On each present it stores `CLOCK_MONOTONIC` ns and the layer's own swapchain number in the ring.
  - It writes a summary every 10 s (fps, 1% low = average of the slowest 1% of frames, median, slowest) to `~/.local/state/sessionscope/layer.log`.
- `src/shm.h` is the shared-memory layout: `/dev/shm/sessionscope-<pid>`, a header (magic `SSLAYER1`, version 1, pid, exe, argv0, SteamAppId, the latest swapchain's size, format, colour space and present mode) followed by an 8192-frame ring.
  - The writer publishes `written` with release ordering. A reader drops frames older than `written_after - capacity` because they may be torn.
  - Any change to the layout bumps `kVersion`, and the Rust reader has to mirror it.
- The layer also reads the overlay block `/dev/shm/sessionscope-overlay-<pid>` (layout `overlay-hook/src/shared.h`, written by the app), logs its figures every 10 s and draws the overlay (`src/render.cpp`, see step 4).
- `src/frames.cpp` builds `sessionscope-frames`, a reader that prints each game's fps once a second for the busiest swapchain, as SessionScope does on Windows. It is the model for the app's reader.
  - It treats a pid it can't see as gone only after 3 s without frames, then removes the block.
- The manifest (`sessionscope_layer.json.in`) is an implicit layer, enabled only by `SESSIONSCOPE_LAYER=1` (in Steam: `SESSIONSCOPE_LAYER=1 %command%`). `DISABLE_SESSIONSCOPE_LAYER=1` turns it off.
  - `library_path` uses `$LIB`, so a 32-bit build can go next to the 64-bit one later. For now it is 64-bit only.
- libstdc++ and libgcc are linked statically, and only `vkNegotiateLoaderLayerInterfaceVersion` is exported (`src/exports.map`). This matters because Proton games run inside the Steam Linux Runtime container (pressure-vessel), whose libstdc++ can be older than the host's.
- Building and testing:
  - `make install` installs for the user, without root: the library goes to `~/.local/share/sessionscope/lib64/`, the reader to `~/.local/share/sessionscope/bin/`, and the manifest to `~/.local/share/vulkan/implicit_layer.d/`. `make uninstall` removes them.
  - `sh test.sh` runs vkcube for 900 frames with the layer and the reader, checks that `/dev/shm` is cleaned up, and checks that the layer stays out without the variable. It sets `DISABLE_LSFG=1`.

**Tested:** Fedora 44 under WSL on Windows, vkcube on the D3D12 Vulkan driver (Dozen). All 900 frames were counted at a steady 62 fps, the reader followed along, nothing was left in shared memory, and the layer did not load without the variable. One bug found on the way: a next-layer `vkGetInstanceProcAddr` must be called with the real instance, never `VK_NULL_HANDLE` (Mesa's device-select layer crashed on it).

**Tested on Bazzite (2026-12-16)**, RTX 5080 (driver 620.85.02), KDE Wayland, 165 Hz TV:
- vkcube on the host: all 900 frames at 165 fps (FIFO), `/dev/shm` cleaned up, layer out without the variable.
- **The Sinking City 2** (app id 2825860, DX12 through vkd3d-proton, Proton-GE, DLSS Frame Generation on):
  - The layer loads inside pressure-vessel. The container's `/dev/shm` is the host's, and the game keeps its host pid: the reader on the host sees it directly.
  - Header: exe is `.../Proton-GE Latest/files/lib/wine/i386-unix/wine64-preloader` (useless for matching), argv0 is `S:\steamapps\common\The Sinking City 2\PlayGround\Binaries\Win64\TheSinkingCity2.exe`, SteamAppId is `2825860`. **The app matches Proton games by SteamAppId, then by the file name of argv0.**
  - Swapchain 1 is replaced by swapchain 2 two seconds later (both 3840x2160, format 44, FIFO). The busiest-swapchain rule picks the right one.
  - Proton helpers (`xalia.exe`, `nvngx_update.exe` and instances with no name) load the layer as well but never present, so they are ignored. vkd3d also opens a device on the Ryzen iGPU (RADV); that does not matter.
  - In game: 161–165 fps, median 6.03 ms, matching the game's own counter (capped at 165 by the TV). Menus and loading ran uncapped at about 237 fps, with stalls of up to 3 s in the first 20 s. **The app should leave loading out of a session's statistics** (or let frames settle first).
  - With frame generation the presents are evenly paced (odd and even intervals both 6.04 ms median), so the layer counts output frames and cannot tell generated ones from rendered ones by timing.
- **lsfg-vk** (Lossless Scaling layer, `VkLayer_LS_frame_generation`) is installed as an implicit layer with no enable variable, so it loads in every Vulkan app. It sits above our layer, so its generated frames are counted as presents (vkcube with its 4× profile gave about 3,600 presents for 900 frames). Plain vkcube segfaults with lsfg-vk loaded, even without our layer. Tests use `DISABLE_LSFG=1`. The Sinking City 2 launch options: `DISABLE_LSFG=1 SESSIONSCOPE_LAYER=1 %command%`.

Still to test: Resonance: A Plague Tale Legacy (app id 2713000, still downloading), a native Vulkan game, and a DX11 (DXVK) game.

## Development on Bazzite

- Build inside a distrobox container. Home is shared, so installs land in the real `~/.local`:

  ```sh
  distrobox create --name ssdev --image fedora:43
  distrobox enter ssdev
  sudo dnf install -y gcc-c++ make libstdc++-static vulkan-headers vulkan-loader-devel vulkan-tools
  ```

  From the host: `distrobox enter ssdev -- make -C ~/SessionScope/linux-layer install`.
- Run Claude Code on the host, so it sees Steam, game processes, `/dev/shm` and the logs directly.
- Start a Steam game with `steam steam://rungameid/<appid>` (Resonance's app id is in its Steam store URL). The maintainer plays; Claude reads the reader's output and `~/.local/state/sessionscope/layer.log`.
- For the Tauri app the container also has `webkit2gtk4.1-devel`, `libappindicator-gtk3-devel`, `librsvg2-devel`, `openssl-devel`, `nodejs` / `npm` and `mingw64-gcc` (Rust comes from the shared `~/.cargo`).
  - `~/.npm` holds entries owned by an old container's sub-uid, so npm runs with `--cache ~/.cache/sessionscope-npm`.
  - Running the debug app: `npx --cache ~/.cache/sessionscope-npm vite --port 5174 --strictPort` in ssdev, and `./target/debug/sessionscope` in `src-tauri` **on the host** (see part 4: in the container it can't read game processes).

The Windows side keeps working from this same branch, so push before switching machines and pull after.
