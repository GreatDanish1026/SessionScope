import { useEffect, useState } from "react";
import { Layers, ShieldAlert } from "lucide-react";

import { isLinux } from "../lib/platform";
import { Toggle } from "../pages/OverlaySettings";
import { getInGameOverlay, setInGameOverlay } from "../services/app";

/**
 * Per-game switch for the in-game overlay: drawn inside the game's frames, for
 * exclusive full screen where the overlay window can't show. Off and locked
 * for games with anti-cheat. While the game runs, says what the overlay does.
 */
export default function InGameOverlayCard({ gameId, playing }) {
  const [view, setView] = useState(null);
  const [error, setError] = useState(null);

  useEffect(() => {
    let alive = true;
    const load = () => getInGameOverlay(gameId).then((v) => alive && setView(v), (e) => alive && setError(String(e)));
    load();
    // The status line follows the running game.
    const timer = playing ? setInterval(load, 2000) : null;
    return () => {
      alive = false;
      if (timer) clearInterval(timer);
    };
  }, [gameId, playing]);

  if (!view) return null;
  const toggle = (on) =>
    setInGameOverlay(gameId, on).then(
      (v) => {
        setError(null);
        setView(v);
      },
      (e) => setError(String(e)),
    );
  const drawing = view.status?.startsWith("Drawing");
  const problem = view.status && /^(Not loaded|Could not)/.test(view.status);

  return (
    <section className="card flex items-start gap-4 px-6 py-5">
      <div
        className="grid h-10 w-10 shrink-0 place-items-center rounded-xl"
        style={{ background: view.blocked ? "rgb(251 179 21 / 0.12)" : "color-mix(in oklab, var(--color-accent) 15%, transparent)" }}
      >
        {view.blocked ? <ShieldAlert size={18} color="var(--color-warning)" /> : <Layers size={18} color="var(--color-accent)" />}
      </div>
      <div className="min-w-0 flex-1">
        <div id={`ingame-${gameId}`} className="text-sm font-semibold">
          {isLinux ? "Frame capture and overlay" : "Draw the overlay inside the game"}
        </div>
        {isLinux ? (
          <p className="mt-0.5 text-xs text-[var(--color-ink-3)]">
            SessionScope's Vulkan layer records the frames and draws the overlay inside the game. In Steam, open the game's
            Properties and add <span className="font-mono text-[var(--color-ink-2)]">SESSIONSCOPE_LAYER=1 %command%</span> to its
            launch options. Proton and native Vulkan games.
          </p>
        ) : (
          <p className="mt-0.5 text-xs text-[var(--color-ink-3)]">
            For games in exclusive full screen, where the overlay window can't show. While you play, SessionScope loads a small
            module into the game that draws the overlay in its own frames. 64-bit DirectX 11 and 12 games.
          </p>
        )}
        {view.blocked && (
          <p className="mt-2 text-xs" style={{ color: "var(--color-warning)" }}>
            {view.blocked}
          </p>
        )}
        {(view.on || isLinux) && view.status && (
          <p className="mt-2 flex items-center gap-1.5 text-xs text-[var(--color-ink-2)]">
            <span
              className={`h-2 w-2 rounded-full ${drawing ? "animate-pulse" : ""}`}
              style={{ background: drawing ? "var(--color-good)" : problem ? "var(--color-critical)" : "var(--color-ink-3)" }}
            />
            {view.status}
          </p>
        )}
        {view.on && !isLinux && !view.status && !view.blocked && (
          <p className="mt-2 text-xs text-[var(--color-ink-2)]">
            {playing ? "Takes effect next time you start the game." : "On: used the next time you play."}
          </p>
        )}
        {error && (
          <p className="mt-2 text-xs" style={{ color: "var(--color-critical)" }}>
            {error}
          </p>
        )}
      </div>
      {!isLinux && (
        <Toggle
          checked={view.on}
          disabled={!!view.blocked && !view.on}
          labelledBy={`ingame-${gameId}`}
          onChange={toggle}
        />
      )}
    </section>
  );
}
