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

1. **Layer prototype: present timing only.** Done; the next step is testing it on Bazzite (see below).
2. **Platform split in the Rust crate.** Move the Windows-specific modules behind one platform module with `cfg(target_os)`, with no change in behaviour on Windows. The Windows-specific ones are `capture` / `presentmon`, `procs`, `telemetry`, `gpu` (partly), `sensors`, `system`, `overlay`, `ingame`, `pccheck`, `nvdrs` / `gamedriver`, `rtss`, `shell`, `setup`, `notify`, `version`.
3. **Linux back ends:**
   - processes from `/proc`: Proton games run as Wine processes, so match them by `SteamAppId` in `/proc/<pid>/environ` and by argv[0], which is the Windows exe path
   - game library from Steam's `libraryfolders.vdf` and app manifests, plus Heroic and Lutris
   - NVML loaded with dlopen for NVIDIA readings
   - amdgpu sysfs for AMD readings
   - CPU temperature from hwmon (`k10temp` / `coretemp`, no root needed)
   - CPU, memory and I/O from `/proc`
   - notifications, a tray icon, and autostart through a `.desktop` file in `~/.config/autostart`

   The app reads the layer's shared memory in place of PresentMon.
4. **Overlay drawn by the layer.**
5. **Packaging** as an AppImage (Bazzite's system image is read-only; Tauri's updater supports AppImage).

Not coming to Linux: NVIDIA driver settings (NVAPI DRS), the Windows PC checks (Linux ones such as CPU governor, GameMode and Proton version can come later), RTSS, PC latency and DLSS frame generation counting (both come from PresentMon), and the Windows-only parts of the limit verdict. The layer could measure GPU time with timestamp queries later.

## The layer (`linux-layer/`)

- `src/layer.cpp` intercepts instance and device creation, swapchain create and destroy, and `vkQueuePresentKHR`, and passes everything straight on.
  - On each present it stores `CLOCK_MONOTONIC` ns and the layer's own swapchain number in the ring.
  - It writes a summary every 10 s (fps, 1% low = average of the slowest 1% of frames, median, slowest) to `~/.local/state/sessionscope/layer.log`.
- `src/shm.h` is the shared-memory layout: `/dev/shm/sessionscope-<pid>`, a header (magic `SSLAYER1`, version 1, pid, exe, argv0, SteamAppId, the latest swapchain's size, format, colour space and present mode) followed by an 8192-frame ring.
  - The writer publishes `written` with release ordering. A reader drops frames older than `written_after - capacity` because they may be torn.
  - Any change to the layout bumps `kVersion`, and the Rust reader has to mirror it.
- `src/frames.cpp` builds `sessionscope-frames`, a reader that prints each game's fps once a second for the busiest swapchain, as SessionScope does on Windows. It is the model for the app's reader.
  - It treats a pid it can't see as gone only after 3 s without frames, then removes the block.
- The manifest (`sessionscope_layer.json.in`) is an implicit layer, enabled only by `SESSIONSCOPE_LAYER=1` (in Steam: `SESSIONSCOPE_LAYER=1 %command%`). `DISABLE_SESSIONSCOPE_LAYER=1` turns it off.
  - `library_path` uses `$LIB`, so a 32-bit build can go next to the 64-bit one later. For now it is 64-bit only.
- libstdc++ and libgcc are linked statically, and only `vkNegotiateLoaderLayerInterfaceVersion` is exported (`src/exports.map`). This matters because Proton games run inside the Steam Linux Runtime container (pressure-vessel), whose libstdc++ can be older than the host's.
- Building and testing:
  - `make install` installs for the user, without root: the library goes to `~/.local/share/sessionscope/lib64/`, the reader to `~/.local/share/sessionscope/bin/`, and the manifest to `~/.local/share/vulkan/implicit_layer.d/`. `make uninstall` removes them.
  - `sh test.sh` runs vkcube for 900 frames with the layer and the reader, checks that `/dev/shm` is cleaned up, and checks that the layer stays out without the variable.

**Tested:** Fedora 44 under WSL on Windows, vkcube on the D3D12 Vulkan driver (Dozen). All 900 frames were counted at a steady 62 fps, the reader followed along, nothing was left in shared memory, and the layer did not load without the variable. One bug found on the way: a next-layer `vkGetInstanceProcAddr` must be called with the real instance, never `VK_NULL_HANDLE` (Mesa's device-select layer crashed on it).

**Not tested yet: Bazzite and a Proton game.** The first test is Resonance: A Plague Tale Legacy (Steam, DX12 with DLSS Frame Generation, so presents alternate rendered and generated frames). It should answer:
- Does the layer load inside pressure-vessel? The log gets an `instance:` line if it does.
- Is the container's `/dev/shm` the host's? The reader finds the game if it is.
- Does the game keep its host pid? If not, the reader prints "pid … not visible from here", and the app has to match games by SteamAppId or argv0 instead.
- Which swapchain is the game's? DXVK and VKD3D can create more than one; the log lists each.
- Does the frame rate match the game's own counter or MangoHud?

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
- For the Tauri app later, the container also needs Rust, Node 20+, `webkit2gtk4.1-devel`, `libappindicator-gtk3-devel`, `librsvg2-devel` and `openssl-devel`.

The Windows side keeps working from this same branch, so push before switching machines and pull after.
