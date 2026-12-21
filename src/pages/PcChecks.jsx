import { useEffect, useState } from "react";
import { CheckCircle2, ExternalLink, FlaskConical, Info, RefreshCw, TriangleAlert } from "lucide-react";

import { getPcChecks, openTarget, runPcCheckAction } from "../services/app";
import { isLinux } from "../lib/platform";

const STATES = {
  warn: { icon: TriangleAlert, color: "var(--color-warning)", label: "Worth changing" },
  info: { icon: Info, color: "var(--color-accent)", label: "Your call" },
  ok: { icon: CheckCircle2, color: "var(--color-good)", label: "Fine" },
};
const ORDER = { warn: 0, info: 1, ok: 2 };

function CheckRow({ check, onAction, busy }) {
  const s = STATES[check.state] ?? STATES.info;
  const Icon = s.icon;
  return (
    <div className="flex items-start gap-4 border-t border-[var(--color-hairline)] py-4 first:border-t-0 first:pt-0 last:pb-0">
      <Icon size={18} className="mt-0.5 shrink-0" color={s.color} aria-label={s.label} />
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-baseline gap-x-3">
          <span className="text-sm font-semibold">{check.title}</span>
          <span className="text-sm text-[var(--color-ink-2)]">{check.found}</span>
        </div>
        <p className="mt-1 text-xs leading-relaxed text-[var(--color-ink-3)]">{check.detail}</p>
        {check.experiment && (
          <p className="mt-1.5 flex items-center gap-1.5 text-xs text-[var(--color-ink-2)]">
            <FlaskConical size={13} color="var(--color-accent)" />
            You can test it on a game: Experiments on the game's page compares sessions with and without it.
          </p>
        )}
      </div>
      <div className="flex shrink-0 flex-col items-end gap-2">
        {check.action && (
          <button
            disabled={busy}
            onClick={() => onAction(check.action[0])}
            className="rounded-lg bg-[var(--color-accent)] px-3 py-1.5 text-xs font-medium text-white hover:opacity-90 disabled:opacity-50"
          >
            {check.action[1]}
          </button>
        )}
        {check.open && (
          <button
            onClick={() => openTarget(check.open[0]).catch(console.error)}
            className="flex items-center gap-1.5 rounded-lg bg-[var(--color-raised)] px-3 py-1.5 text-xs font-medium hover:bg-[var(--color-axis)]"
          >
            {check.open[1]} <ExternalLink size={12} />
          </button>
        )}
      </div>
    </div>
  );
}

export default function PcChecks() {
  const [checks, setChecks] = useState(null);
  const [error, setError] = useState(null);
  const [busy, setBusy] = useState(false);

  const load = () => {
    setError(null);
    return getPcChecks().then(setChecks, (e) => setError(String(e)));
  };
  useEffect(() => {
    load();
    // Settings changed elsewhere show when the user comes back.
    const onFocus = () => load();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, []);

  const act = (action) => {
    setBusy(true);
    runPcCheckAction(action)
      .then(load, (e) => setError(String(e)))
      .finally(() => setBusy(false));
  };

  const sorted = checks ? [...checks].sort((a, b) => ORDER[a.state] - ORDER[b.state]) : [];
  const warnings = sorted.filter((c) => c.state === "warn").length;

  return (
    <div className="mx-auto flex max-w-5xl flex-col gap-6">
      <header className="flex items-end justify-between gap-4">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">PC checks</h1>
          <p className="mt-1 text-sm text-[var(--color-ink-2)]">
            {isLinux
              ? "System, BIOS and driver settings that affect games. SessionScope only reads them: each one says what it does and where to change it."
              : "Windows, BIOS and driver settings that affect games. SessionScope only reads them: each one says what it does and where to change it."}
          </p>
        </div>
        <button
          onClick={load}
          className="flex shrink-0 items-center gap-1.5 rounded-lg bg-[var(--color-raised)] px-3 py-2 text-xs font-medium hover:bg-[var(--color-axis)]"
        >
          <RefreshCw size={13} /> Check again
        </button>
      </header>

      {error && <div className="text-sm text-[var(--color-critical)]">{error}</div>}

      {checks && (
        <div className="text-sm text-[var(--color-ink-2)]">
          {warnings
            ? `${warnings} setting${warnings === 1 ? "" : "s"} worth changing.`
            : "Nothing here is holding your games back."}
        </div>
      )}

      {checks ? (
        <section className="card px-6 py-5">
          {sorted.map((c) => (
            <CheckRow key={c.id} check={c} onAction={act} busy={busy} />
          ))}
        </section>
      ) : (
        !error && <div className="text-sm text-[var(--color-ink-3)]">Checking…</div>
      )}

      <p className="text-xs text-[var(--color-ink-3)]">
        {isLinux
          ? "Every session records SMT, GameMode, the Proton version, NTSync and Wine's display driver, so a game's Compare can set sessions with one against the other. Experiments on a game's page try a change for a few sessions and tell you if it helped."
          : "Some settings can be set per game: each game's page has its NVIDIA driver settings (frame cap, Resizable BAR) and Experiments, which try a change for a few sessions and tell you if it helped."}
      </p>
    </div>
  );
}
