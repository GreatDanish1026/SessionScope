import { useState } from "react";
import { Activity, ArrowRight, Gamepad2, Layers, Power, ShieldCheck, Thermometer } from "lucide-react";

import { storeInfo } from "../components/StoreBadge";
import { finishSetup, setAutostart, setOverlaySettings } from "../services/app";
import { isLinux } from "../lib/platform";
import { DesktopHotkey, HotkeyField } from "./OverlaySettings";
import { CaptureRights, CpuTemperature, Row, Toggle } from "./Settings";

/*
 * First-run setup: one page, four short steps, every one optional. Shown
 * until "Start using SessionScope" (installs that already have sessions skip
 * it). Everything here is also in Settings.
 */

function Step({ n, icon: Icon, title, text, children }) {
  return (
    <section className="card flex gap-5 p-6">
      <div className="flex flex-col items-center gap-2">
        <div className="grid h-10 w-10 place-items-center rounded-xl bg-[var(--color-raised)]">
          <Icon size={18} color="var(--color-accent)" />
        </div>
        <span className="tabular text-xs text-[var(--color-ink-3)]">{n} / 5</span>
      </div>
      <div className="min-w-0 flex-1">
        <h2 className="text-base font-semibold">{title}</h2>
        <p className="mt-1 text-sm text-[var(--color-ink-2)]">{text}</p>
        <div className="mt-4">{children}</div>
      </div>
    </section>
  );
}

function FoundGames({ games }) {
  const installed = games.filter((g) => g.installed && !g.ignored);
  const byStore = {};
  for (const g of installed) byStore[g.store] = (byStore[g.store] ?? 0) + 1;
  const stores = Object.entries(byStore).sort((a, b) => b[1] - a[1]);
  if (!installed.length) {
    return (
      <p className="text-sm text-[var(--color-ink-3)]">
        No installed games found yet. Games installed outside a store can be added later in Games → Library folders.
      </p>
    );
  }
  return (
    <div>
      <div className="tabular text-3xl font-semibold tracking-tight">
        {installed.length} <span className="text-base font-normal text-[var(--color-ink-2)]">games found</span>
      </div>
      <div className="mt-3 flex flex-wrap gap-2">
        {stores.map(([store, n]) => (
          <span key={store} className="flex items-center gap-2 rounded-full bg-[var(--color-raised)] px-3 py-1 text-xs">
            <span className="h-2 w-2 rounded-full" style={{ background: storeInfo(store).color }} />
            {storeInfo(store).label}
            <span className="tabular text-[var(--color-ink-2)]">{n}</span>
          </span>
        ))}
      </div>
    </div>
  );
}

export default function Setup({ settings, games, overlay, onSettings, onOverlay, onDone }) {
  const [error, setError] = useState(null);
  const [busy, setBusy] = useState(false);
  const run = (promise, apply) =>
    promise.then(
      (next) => {
        setError(null);
        apply(next);
      },
      (e) => setError(String(e)),
    );
  const ov = overlay?.settings;
  const saveOverlay = (patch) => run(setOverlaySettings({ ...ov, ...patch }), onOverlay);
  const auto = settings.autostart;

  return (
    <div className="app-backdrop h-full overflow-y-auto">
      <div className="mx-auto flex max-w-3xl flex-col gap-5 px-8 py-12">
        <header className="mb-3 flex items-center gap-4">
          <div className="grid h-14 w-14 place-items-center rounded-2xl bg-gradient-to-br from-[#3b9cff] to-[#9a80fb] shadow-lg">
            <Activity size={28} color="white" />
          </div>
          <div>
            <h1 className="text-3xl font-semibold tracking-tight">Welcome to SessionScope</h1>
            <p className="mt-1 text-sm text-[var(--color-ink-2)]">
              Every game you play is detected and measured automatically. Five quick choices and you are set; all of them
              can be changed later in Settings.
            </p>
          </div>
        </header>

        <Step
          n={1}
          icon={Gamepad2}
          title="Your games"
          text={
            isLinux
              ? "SessionScope looked through your Steam libraries. A game counts as soon as it runs: nothing to set up per game."
              : "SessionScope looked through Steam, Epic, GOG, EA, Ubisoft and Xbox. A game counts as soon as it runs: nothing to set up per game."
          }
        >
          <FoundGames games={games} />
        </Step>

        <Step
          n={2}
          icon={ShieldCheck}
          title="Frame capture"
          text={
            isLinux
              ? "Frame times come from SessionScope's Vulkan layer, which loads into games started with SESSIONSCOPE_LAYER=1 %command% in their Steam launch options. Proton games (DirectX through DXVK or vkd3d-proton) and native Vulkan games."
              : "Frame times come from PresentMon, which Windows only allows for administrators and members of the Performance Log Users group. Joining the group asks once, then never again."
          }
        >
          <CaptureRights settings={settings} onChanged={onSettings} title={settings.captureRights === "none" ? "Not allowed yet" : "Allowed"} />
        </Step>

        <Step
          n={3}
          icon={Thermometer}
          title={isLinux ? "CPU temperature" : "CPU temperature (optional)"}
          text={
            isLinux
              ? "Read from the kernel's CPU sensor: nothing to set up."
              : "Reading the CPU sensor needs administrator rights and the free PawnIO driver. Setting up asks Windows once; you can also do it later in Settings."
          }
        >
          <CpuTemperature />
        </Step>

        <Step
          n={4}
          icon={Layers}
          title="In-game overlay"
          text={
            isLinux
              ? "Live FPS, frame times and GPU / CPU load drawn inside the game by the same Vulkan layer. Position, size and what it shows are in Settings."
              : "Live FPS, frame times and GPU / CPU load on top of the game, in its own see-through window. Position, size and what it shows are in Settings."
          }
        >
          {ov ? (
            <div>
              <Row title="Show the overlay while a game is logged">
                <Toggle checked={ov.enabled} onChange={(enabled) => saveOverlay({ enabled })} />
              </Row>
              {overlay.hotkeyDesktop ? (
                <Row title="Hotkey" detail="Turns the overlay on and off from inside a game. Change it in the desktop's shortcut settings.">
                  <DesktopHotkey bound={overlay.hotkeyBound} onError={setError} />
                </Row>
              ) : (
                <Row title="Hotkey" detail="Turns the overlay on and off from inside a game.">
                  <HotkeyField value={ov.hotkey} onChange={(hotkey) => saveOverlay({ hotkey })} />
                </Row>
              )}
            </div>
          ) : null}
        </Step>

        <Step
          n={5}
          icon={Power}
          title={isLinux ? "Start at login" : "Start with Windows"}
          text={
            isLinux
              ? "SessionScope can only log games while it runs. Starting at login in the tray uses almost nothing until a game starts."
              : "SessionScope can only log games while it runs. Starting with Windows in the tray uses almost nothing until a game starts."
          }
        >
          <div>
            <Row title={`Start SessionScope when I ${isLinux ? "log in" : "sign in"}`}>
              <Toggle checked={auto.enabled} onChange={(on) => run(setAutostart(on, true), onSettings)} />
            </Row>
            <Row title="Start in the tray" detail="No window at sign-in; open it from the tray icon.">
              <Toggle
                checked={auto.minimized}
                disabled={!auto.enabled}
                onChange={(min) => run(setAutostart(true, min), onSettings)}
              />
            </Row>
          </div>
        </Step>

        {error && (
          <div className="text-sm" style={{ color: "var(--color-critical)" }}>
            {error}
          </div>
        )}
        <div className="flex items-center justify-end gap-4 pt-2">
          {settings.captureRights === "none" && (
            <span className="text-xs text-[var(--color-ink-3)]">Without frame capture, play time and hardware are still logged.</span>
          )}
          <button
            disabled={busy}
            onClick={() => {
              setBusy(true);
              finishSetup().then(onDone, (e) => {
                setBusy(false);
                setError(String(e));
              });
            }}
            className="flex items-center gap-2 rounded-xl bg-[var(--color-accent)] px-5 py-3 text-sm font-semibold text-white shadow-lg hover:opacity-90 disabled:opacity-50"
          >
            Start using SessionScope <ArrowRight size={16} />
          </button>
        </div>
      </div>
    </div>
  );
}
