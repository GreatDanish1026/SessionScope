import { useEffect, useState } from "react";
import { FlaskConical, Trash2 } from "lucide-react";

import { CompareTable } from "./GroupCompare";
import { formatDuration } from "../lib/format";
import { deleteExperiment, finishExperiment, getExperiments, onEvent, startExperiment } from "../services/app";

const MIN_MS = 20 * 60_000;

const VERDICTS = {
  better: { label: "Helped", color: "var(--color-good)" },
  worse: { label: "Made it worse", color: "var(--color-serious)" },
  same: { label: "No real difference", color: "var(--color-ink-2)" },
  notEnough: { label: "Needs more play", color: "var(--color-ink-3)" },
};

const title = (e) => (e.name === "Frame cap (driver)" ? `Frame cap ${e.trial}` : `${e.name.replace(" (driver)", "")} ${e.trial}`);

function Progress({ label, ms, color }) {
  const share = Math.min(1, ms / MIN_MS);
  return (
    <div className="flex min-w-0 flex-1 flex-col gap-1">
      <div className="flex justify-between text-xs text-[var(--color-ink-2)]">
        <span>{label}</span>
        <span className="tabular">
          {formatDuration(ms)} / {formatDuration(MIN_MS)}
        </span>
      </div>
      <div className="h-1.5 overflow-hidden rounded-full bg-[var(--color-raised)]">
        <div className="h-full rounded-full" style={{ width: `${share * 100}%`, background: color }} />
      </div>
    </div>
  );
}

function VerdictChip({ result }) {
  const v = VERDICTS[result?.verdict] ?? VERDICTS.notEnough;
  return (
    <span className="rounded-full px-2.5 py-0.5 text-xs font-medium" style={{ color: v.color, background: "var(--color-raised)" }}>
      {v.label}
    </span>
  );
}

function Running({ e, onDone, busy }) {
  const ready = e.result?.verdict && e.result.verdict !== "notEnough";
  return (
    <div className="rounded-xl border border-[var(--color-hairline)] px-5 py-4">
      <div className="flex flex-wrap items-center gap-3">
        <span className="text-sm font-semibold">Testing: {title(e)}</span>
        <span className="text-xs text-[var(--color-ink-3)]">
          instead of {e.baseline}, since {new Date(e.startedAt).toLocaleDateString(undefined, { day: "numeric", month: "short" })}
        </span>
        <span className="ml-auto">
          <VerdictChip result={e.result} />
        </span>
      </div>
      {e.toDo && (
        <p className="mt-3 rounded-lg px-3 py-2 text-xs" style={{ background: "rgb(251 179 21 / 0.12)", color: "var(--color-warning)" }}>
          {e.toDo}
        </p>
      )}
      <div className="mt-4 flex flex-wrap gap-6">
        <Progress label={`Without (${e.baseline})`} ms={e.baselineMs} color="var(--color-series-4)" />
        <Progress label={`With (${e.trial})`} ms={e.trialMs} color="var(--metric-fps)" />
      </div>
      {e.result && <p className="mt-3 text-sm text-[var(--color-ink-2)]">{e.result.text}</p>}
      {ready && e.comparison && (
        <CompareTable result={e.comparison} before={`Without (${e.baseline})`} after={`With (${e.trial})`} />
      )}
      <div className="mt-4 flex flex-wrap items-center gap-2">
        <button
          disabled={busy}
          onClick={() => onDone(e.id, true)}
          className="rounded-lg bg-[var(--color-accent)] px-3 py-1.5 text-xs font-medium text-white hover:opacity-90 disabled:opacity-50"
        >
          {e.appliedByApp ? "Keep the change" : "Finish"}
        </button>
        {e.appliedByApp ? (
          <button
            disabled={busy}
            onClick={() => onDone(e.id, false)}
            className="rounded-lg bg-[var(--color-raised)] px-3 py-1.5 text-xs font-medium hover:bg-[var(--color-axis)] disabled:opacity-50"
          >
            Undo it
          </button>
        ) : (
          <span className="text-xs text-[var(--color-ink-3)]">
            SessionScope doesn't change this one: set it back yourself if it didn't help.
          </span>
        )}
      </div>
    </div>
  );
}

const HINT_COLORS = { try: "var(--color-good)", unclear: "var(--color-ink-2)", no: "var(--color-warning)" };

function Offer({ offer, avgFps, onStart, busy, playing }) {
  const suggested = avgFps ? Math.max(30, Math.floor((avgFps * 0.92) / 5) * 5) : 60;
  const [fps, setFps] = useState(String(suggested));
  // DXVK changes files the running game has open.
  const waits = offer.name === "DXVK" && playing;
  const isCap = offer.name === "Frame cap (driver)";
  return (
    <div className="flex items-start gap-4 border-t border-[var(--color-hairline)] py-3 first:border-t-0">
      <div className="min-w-0 flex-1">
        <div className="text-sm">
          {offer.title}
          <span className="ml-2 text-xs text-[var(--color-ink-3)]">now {offer.current}</span>
        </div>
        <p className="mt-0.5 text-xs text-[var(--color-ink-3)]">{offer.detail}</p>
        {offer.hint && (
          <p className="mt-1 text-xs" style={{ color: HINT_COLORS[offer.hint.level] }}>
            {offer.hint.text}
          </p>
        )}
        {offer.blocked && <p className="mt-1 text-xs text-[var(--color-warning)]">Can't be used here: {offer.blocked}</p>}
        {waits && !offer.blocked && <p className="mt-1 text-xs text-[var(--color-ink-3)]">Close the game to change this.</p>}
      </div>
      <div className="flex shrink-0 items-center gap-2">
        {isCap && (
          <label className="flex items-center gap-1.5 text-sm">
            <input
              type="number"
              min={20}
              max={1023}
              value={fps}
              aria-label="Cap in fps"
              onChange={(ev) => setFps(ev.target.value)}
              className="tabular w-20 rounded-lg bg-[var(--color-raised)] px-2 py-1.5 text-right outline-none"
            />
            fps
          </label>
        )}
        {!offer.blocked && (
          <button
            disabled={busy || waits}
            onClick={() => onStart(offer.name, isCap ? fps : null)}
            className="rounded-lg bg-[var(--color-raised)] px-3 py-1.5 text-xs font-medium hover:bg-[var(--color-axis)] disabled:opacity-50"
          >
            {offer.name === "DXVK" && offer.current === "on" ? "Turn off" : "Try it"}
          </button>
        )}
      </div>
    </div>
  );
}

/**
 * Experiments: change one setting for a few sessions of this game and get a
 * verdict from comparing them with the sessions without it.
 */
export default function ExperimentsCard({ gameId, avgFps, playing }) {
  const [data, setData] = useState(null);
  const [error, setError] = useState(null);
  const [busy, setBusy] = useState(false);

  const load = () => getExperiments(gameId).then(setData, (e) => setError(String(e)));
  useEffect(() => {
    load();
    return onEvent("sessions-changed", load);
  }, [gameId]);

  if (!data || (!data.offers.length && !data.experiments.length)) return null;

  const run = (p) => {
    setBusy(true);
    setError(null);
    p.then(load, (e) => setError(String(e))).finally(() => setBusy(false));
  };
  const running = data.experiments.find((e) => e.endedAt == null);
  const past = data.experiments.filter((e) => e.endedAt != null);

  return (
    <section className="card px-6 py-5">
      <div className="mb-4 flex items-start gap-3">
        <FlaskConical size={16} className="mt-0.5 shrink-0" color="var(--color-accent)" />
        <div>
          <h2 className="text-sm font-semibold">Experiments</h2>
          <p className="text-xs text-[var(--color-ink-3)]">
            Try one change for a few sessions and see if it helps this game. SessionScope compares {formatDuration(MIN_MS)}+ of play
            with the change against your sessions without it, and only calls it better or worse when the difference is bigger than
            how much your sessions vary on their own. Play as you normally do.
          </p>
        </div>
      </div>

      {running ? (
        <Running e={running} busy={busy} onDone={(id, keep) => run(finishExperiment(id, keep))} />
      ) : (
        <div>
          {data.offers.map((o) => (
            <Offer key={o.name} offer={o} avgFps={avgFps} busy={busy} playing={playing} onStart={(name, trial) => run(startExperiment(gameId, name, trial))} />
          ))}
          {playing && data.offers.some((o) => o.appliedByApp && o.name !== "DXVK") && (
            <p className="mt-2 text-xs text-[var(--color-ink-3)]">Driver changes take effect the next time the game starts.</p>
          )}
        </div>
      )}

      {error && <p className="mt-3 text-xs text-[var(--color-critical)]">{error}</p>}

      {past.length > 0 && (
        <div className="mt-5">
          <h3 className="mb-2 text-xs font-medium text-[var(--color-ink-2)]">Earlier experiments</h3>
          {past.map((e) => (
            <div key={e.id} className="flex items-center gap-3 border-t border-[var(--color-hairline)] py-2 text-sm">
              <span className="min-w-0 flex-1 truncate">
                {title(e)} <span className="text-xs text-[var(--color-ink-3)]">vs {e.baseline}</span>
              </span>
              <span className="text-xs text-[var(--color-ink-3)]">{e.result?.text}</span>
              <VerdictChip result={e.result} />
              <span className="w-14 text-right text-xs text-[var(--color-ink-3)]">{e.outcome === "kept" ? "kept" : "undone"}</span>
              <button
                aria-label="Delete experiment"
                onClick={() => run(deleteExperiment(e.id))}
                className="rounded p-1 text-[var(--color-ink-3)] hover:text-[var(--color-ink)]"
              >
                <Trash2 size={13} />
              </button>
            </div>
          ))}
        </div>
      )}
    </section>
  );
}
