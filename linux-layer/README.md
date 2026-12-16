# SessionScope Vulkan layer (Linux prototype)

The first piece of SessionScope for Linux: a Vulkan layer that times every frame a game presents. Proton runs DirectX 11 and 12 games on Vulkan (DXVK, VKD3D-Proton), so one layer covers them and native Vulkan games alike. Later it will also draw the in-game overlay; for now it only records.

- Each frame's present time goes into shared memory, `/dev/shm/sessionscope-<pid>` (layout in `src/shm.h`), for SessionScope to read like it reads PresentMon on Windows.
- Every 10 s it writes a summary (fps, 1% low, median and slowest frame) to `~/.local/state/sessionscope/layer.log`.
- `sessionscope-frames` reads the shared memory and prints each game's frame rate once a second: a test tool until SessionScope itself reads it.
- It is only loaded into games started with `SESSIONSCOPE_LAYER=1`. Nothing else on the system sees it.

## Build and install (Bazzite, desktop mode)

Build inside a distrobox container (the home folder is shared, so the install lands in your real `~/.local`):

```sh
distrobox create --name ssdev --image fedora:43
distrobox enter ssdev
sudo dnf install -y gcc-c++ make libstdc++-static vulkan-headers vulkan-loader-devel vulkan-tools
cd ~/SessionScope/linux-layer        # wherever the repository is cloned
make install
```

`make install` needs no root: the layer goes to `~/.local/share/sessionscope/lib64/`, its manifest to `~/.local/share/vulkan/implicit_layer.d/`. `make uninstall` removes both.

## Tests

1. **vkcube** (inside the container): `sh test.sh`. It runs vkcube for 900 frames with the layer, prints the reader's per-second readings and the log, checks nothing is left in `/dev/shm`, and checks that vkcube without `SESSIONSCOPE_LAYER=1` doesn't load it.
2. **A Proton game** (Resonance): in Steam, Properties → Launch options: `SESSIONSCOPE_LAYER=1 %command%`. Start the game, and in a terminal on the host (Konsole, not the container):

   ```sh
   ~/.local/share/sessionscope/bin/sessionscope-frames
   ```

   It should print the game's exe (argv0 = the Windows path), its SteamAppId and a reading every second. Compare the frame rate with the game's own counter or MangoHud. After quitting, send `~/.local/state/sessionscope/layer.log` and the reader's output.
3. **A native Linux Vulkan game**, the same way, if you have one.

What the Proton test answers:
- Does the layer load inside the Steam Linux Runtime container (pressure-vessel)? The log gets an `instance:` line if it does.
- Is the container's `/dev/shm` the host's? The reader finds the game if it is.
- Does the game keep its host pid? If the reader says "pid … not visible from here", the container has its own pid numbers and SessionScope must match games another way.
- Which swapchain is the game's? DXVK and VKD3D can create several; the log lists each.

## Status

Tested on Fedora 44 (WSL, vkcube on the D3D12 Vulkan driver): every frame counted, reader follows live, shared memory removed on exit, layer stays out without the variable. Not yet tested with a real game or on Bazzite.

64-bit games only for now; `$LIB` in the manifest leaves room for a 32-bit build.
