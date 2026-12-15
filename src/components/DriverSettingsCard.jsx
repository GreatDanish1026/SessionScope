import { useEffect, useState } from "react";
import { ChevronDown, Cpu } from "lucide-react";

import { getGameDriverSettings, setGameDriverSetting } from "../services/app";

function SourceBadge({ source }) {
  if (source === "default") return null;
  const game = source === "game";
  return (
    <span
      className="rounded-full px-2 py-0.5 text-[10px] font-medium"
      style={{
        background: game ? "color-mix(in oklab, var(--color-accent) 18%, transparent)" : "var(--color-raised)",
        color: game ? "var(--color-accent)" : "var(--color-ink-2)",
      }}
    >
      {game ? "Set for this game" : "NVIDIA's for this game"}
    </span>
  );
}

function FrameRate({ c, busy, onSet }) {
  const [text, setText] = useState(c.number ? String(c.number) : "");
  useEffect(() => setText(c.number ? String(c.number) : ""), [c.number]);
  const apply = () => {
    const fps = Math.round(Number(text));
    if (fps >= 20 && fps <= 1023 && fps !== c.number) onSet(2, fps);
  };
  return (
    <div className="flex items-center gap-2">
      <select
        aria-label={c.label}
        disabled={busy}
        value={c.selected ?? 0}
        onChange={(e) => {
          const v = Number(e.target.value);
          if (v === 2) {
            const fps = Number(text) || 60;
            setText(String(fps));
            onSet(2, fps);
          } else onSet(v);
        }}
        className="min-w-0 rounded-lg bg-[var(--color-raised)] px-3 py-1.5 text-sm outline-none"
      >
        <option value={0}>Default ({c.defaultText})</option>
        <option value={1}>{c.options[0]}</option>
        <option value={2}>{c.options[1]}</option>
      </select>
      {c.selected === 2 && (
        <label className="flex items-center gap-1.5 text-sm">
          <input
            type="number"
            min={20}
            max={1023}
            value={text}
            disabled={busy}
            aria-label="Frame cap in fps"
            onChange={(e) => setText(e.target.value)}
            onBlur={apply}
            onKeyDown={(e) => e.key === "Enter" && apply()}
            className="tabular w-20 rounded-lg bg-[var(--color-raised)] px-2 py-1.5 text-right outline-none"
          />
          fps
        </label>
      )}
    </div>
  );
}

function Row({ c, busy, onSet }) {
  return (
    <div className="flex items-start gap-4 border-t border-[var(--color-hairline)] py-3">
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-2 text-sm">
          {c.label}
          <SourceBadge source={c.source} />
        </div>
        <p className="mt-0.5 text-xs text-[var(--color-ink-3)]">{c.help}</p>
      </div>
      <div className="shrink-0 pt-0.5">
        {c.kind === "frameRate" ? (
          <FrameRate c={c} busy={busy} onSet={onSet} />
        ) : (
          <select
            aria-label={c.label}
            disabled={busy}
            value={c.selected ?? -1}
            onChange={(e) => onSet(Number(e.target.value))}
            className="max-w-[22rem] rounded-lg bg-[var(--color-raised)] px-3 py-1.5 text-sm outline-none"
          >
            {c.selected == null && (
              <option value={-1} disabled>
                Other (set elsewhere)
              </option>
            )}
            <option value={0}>Default ({c.defaultText})</option>
            {c.options.map((o, i) => (
              <option key={o} value={i + 1}>
                {o}
              </option>
            ))}
          </select>
        )}
      </div>
    </div>
  );
}

/**
 * The game's NVIDIA driver settings: the per-program settings of the NVIDIA
 * app, in the game's driver profile. Changes take effect the next time the
 * game starts.
 */
export default function DriverSettingsCard({ gameId }) {
  const [view, setView] = useState(null);
  const [error, setError] = useState(null);
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  const [open, setOpen] = useState(() => localStorage.getItem("driverSettingsOpen") !== "0");

  const load = () => getGameDriverSettings(gameId).then(setView, (e) => setError(String(e)));
  useEffect(() => {
    load();
  }, [gameId]);

  // No NVIDIA driver: say nothing.
  if (!view || !view.available) return null;

  const set = (key, choice, number = null) => {
    setError(null);
    setSaved(false);
    setBusy(true);
    setGameDriverSetting(gameId, key, choice, number)
      .then(
        () => setSaved(true),
        (e) => setError(String(e)),
      )
      .then(load)
      .finally(() => setBusy(false));
  };
  const toggle = () => {
    localStorage.setItem("driverSettingsOpen", open ? "0" : "1");
    setOpen(!open);
  };

  const groups = [];
  for (const c of view.controls) {
    let g = groups.find((x) => x.name === c.group);
    if (!g) groups.push((g = { name: c.group, controls: [] }));
    g.controls.push(c);
  }
  const own = view.controls.filter((c) => c.source === "game").length;

  return (
    <section className="card px-6 py-5">
      <button onClick={toggle} aria-expanded={open} className="flex w-full items-start gap-3 text-left">
        <Cpu size={16} className="mt-0.5 shrink-0" color="var(--color-accent)" />
        <div className="min-w-0 flex-1">
          <h2 className="text-sm font-semibold">NVIDIA driver settings for this game</h2>
          <p className="text-xs text-[var(--color-ink-3)]">
            The NVIDIA app's per-game settings, without the NVIDIA app. Saved in the game's driver profile
            {view.profile ? ` (“${view.profile}”)` : ""}; they take effect the next time the game starts.
            {own ? ` ${own} set for this game.` : ""}
          </p>
        </div>
        <ChevronDown size={16} className={`mt-0.5 shrink-0 transition-transform ${open ? "rotate-180" : ""}`} />
      </button>

      {open &&
        (view.reason ? (
          <p className="mt-3 text-sm text-[var(--color-ink-2)]">{view.reason}</p>
        ) : (
          <>
            {view.nvidiaProfile && (
              <p className="mt-3 text-xs text-[var(--color-ink-3)]">
                NVIDIA made this game's profile, so changing it needs administrator rights: Windows asks first. Default puts
                back NVIDIA's value for the game, or the global one.
              </p>
            )}
            {groups.map((g) => (
              <div key={g.name} className="mt-4">
                <h3 className="pb-1 text-xs font-medium text-[var(--color-ink-2)]">{g.name}</h3>
                {g.controls.map((c) => (
                  <Row key={c.key} c={c} busy={busy} onSet={(choice, number) => set(c.key, choice, number)} />
                ))}
              </div>
            ))}
          </>
        ))}
      {busy && <p className="mt-2 text-xs text-[var(--color-ink-3)]">Saving…</p>}
      {saved && !busy && !error && <p className="mt-2 text-xs text-[var(--color-ink-3)]">Saved. Restart the game if it's running.</p>}
      {error && <p className="mt-2 text-xs text-[var(--color-critical)]">{error}</p>}
    </section>
  );
}
