import { useEffect, useState } from "react";
import { fgDelayMs } from "../lib/fgDelay";
import { ArrowRight, GitCompare } from "lucide-react";

import { formatDuration } from "../lib/format";
import { Delta, LIMITS } from "../pages/SessionPage";
import { compareGroups, getCompareOptions, onEvent } from "../services/app";

const num = (v, d = 0) =>
  v == null ? "—" : v.toLocaleString(undefined, { minimumFractionDigits: d, maximumFractionDigits: d });

const keyId = (k) => JSON.stringify([k.kind, k.value, !!k.without]);

function label(k) {
  switch (k.kind) {
    case "tag":
      return k.without ? `Without “${k.value}”` : `Tagged “${k.value}”`;
    case "version":
      return `Version ${k.value}`;
    case "build":
      return `Steam build ${k.value}`;
    case "driver":
      return `Driver ${k.value}`;
    case "setup":
      return k.without ? `Without ${k.value}` : `With ${k.value}`;
    case "setup_version":
      return k.value;
    case "frame_generation":
      return k.without ? "Frame generation off" : "Frame generation on";
    default:
      return k.value;
  }
}

/** Before and after: the most-used tag against the rest, then frame
 * generation off / on, then a setup item (ReShade, DLSS ...) with and
 * without, else the last two of a kind. */
function defaults(options) {
  for (const kind of ["tag", "frame_generation", "setup"]) {
    const withs = options.filter((o) => o.key.kind === kind && !o.key.without);
    for (const t of [...withs].sort((x, y) => y.sessions - x.sessions)) {
      const rest = options.find((o) => o.key.kind === kind && o.key.without && o.key.value === t.key.value);
      if (rest) return [rest.key, t.key];
    }
  }
  for (const kind of ["setup_version", "version", "build", "driver"]) {
    const list = options.filter((o) => o.key.kind === kind);
    if (list.length >= 2) return [list[list.length - 2].key, list[list.length - 1].key];
  }
  return [null, null];
}

// `name` (not `label`: that is the option text function above).
function GroupSelect({ value, options, onChange, color, name }) {
  return (
    <div className="flex min-w-0 flex-1 items-center gap-2">
      <span className="h-2.5 w-2.5 shrink-0 rounded-full" style={{ background: color }} />
      <select
        aria-label={name}
        value={value ? keyId(value) : ""}
        onChange={(e) => onChange(options.find((o) => keyId(o.key) === e.target.value)?.key ?? null)}
        className="min-w-0 flex-1 rounded-lg bg-[var(--color-raised)] px-3 py-2 text-sm outline-none"
      >
        {options.map((o) => (
          <option key={keyId(o.key)} value={keyId(o.key)}>
            {label(o.key)} · {o.sessions} session{o.sessions === 1 ? "" : "s"}
          </option>
        ))}
      </select>
    </div>
  );
}

function VerdictCell({ verdict }) {
  const total = verdict.gpu + verdict.cpu + (verdict.both ?? 0) + verdict.capped + verdict.mixed;
  if (!verdict.main || !total) return <span className="text-[var(--color-ink-3)]">—</span>;
  const parts = ["gpu", "cpu", "both", "capped", "mixed"].filter((k) => verdict[k] > 0);
  return (
    <div className="flex flex-col items-end gap-1">
      <span>
        {LIMITS[verdict.main].label} <span className="text-[var(--color-ink-3)]">{Math.round((verdict[verdict.main] / total) * 100)}%</span>
      </span>
      <div className="flex h-1.5 w-full max-w-[7rem] gap-[2px] overflow-hidden rounded-full">
        {parts.map((k) => (
          <div key={k} title={`${LIMITS[k].label} ${Math.round((verdict[k] / total) * 100)}%`} style={{ width: `${(verdict[k] / total) * 100}%`, background: LIMITS[k].color }} />
        ))}
      </div>
    </div>
  );
}

export default function GroupCompare({ gameId }) {
  const [options, setOptions] = useState(null);
  const [a, setA] = useState(null);
  const [b, setB] = useState(null);
  const [result, setResult] = useState(null);
  const [error, setError] = useState(null);

  useEffect(() => {
    const load = () =>
      getCompareOptions(gameId).then((opts) => {
        setOptions(opts);
        const ids = new Set(opts.map((o) => keyId(o.key)));
        const [da, db] = defaults(opts);
        setA((cur) => (cur && ids.has(keyId(cur)) ? cur : da));
        setB((cur) => (cur && ids.has(keyId(cur)) ? cur : db));
      }, (e) => setError(String(e)));
    load();
    const off = onEvent("sessions-changed", load);
    return () => off();
  }, [gameId]);

  useEffect(() => {
    if (!a || !b) return setResult(null);
    let alive = true;
    compareGroups(gameId, a, b).then((r) => alive && setResult(r), (e) => alive && setError(String(e)));
    return () => {
      alive = false;
    };
  }, [gameId, a, b, options]);

  if (!options) return null;

  const rows = result
    ? [
        ["Sessions", result.a.sessions, result.b.sessions, null, ""],
        ["Play time with frame data", result.a.gameplayMs, result.b.gameplayMs, "time", ""],
        ["Average FPS", result.a.avgFps, result.b.avgFps, true, " fps"],
        ...(result.a.renderedFps != null || result.b.renderedFps != null
          ? [
              ["Rendered by the game", result.a.renderedFps ?? result.a.avgFps, result.b.renderedFps ?? result.b.avgFps, true, " fps"],
              // Held back for frame generation (0 without it): the least delay it adds.
              ["Delay from frame generation", fgDelayMs(result.a.avgFps, result.a.renderedFps) ?? 0, fgDelayMs(result.b.avgFps, result.b.renderedFps) ?? 0, false, " ms", 1],
            ]
          : []),
        ["1% low", result.a.low1pctFps, result.b.low1pctFps, true, " fps"],
        ["0.1% low", result.a.low01pctFps, result.b.low01pctFps, true, " fps"],
        ["99th percentile frame", result.a.p99FrameMs, result.b.p99FrameMs, false, " ms", 1],
        ["Stutters per hour", result.a.stuttersPerHour, result.b.stuttersPerHour, false, ""],
        ["GPU load", result.a.avgGpuPct, result.b.avgGpuPct, null, "%"],
        ["CPU time per frame", result.a.avgCpuBusyMs, result.b.avgCpuBusyMs, false, " ms", 1],
        ["GPU time per frame", result.a.avgGpuBusyMs, result.b.avgGpuBusyMs, false, " ms", 1],
        ["Max VRAM", result.a.maxVramMb, result.b.maxVramMb, null, " MB"],
        ...(result.a.avgPcLatencyMs != null && result.b.avgPcLatencyMs != null
          ? [["PC latency", result.a.avgPcLatencyMs, result.b.avgPcLatencyMs, false, " ms", 1]]
          : []),
        ...(result.a.avgInputLatencyMs != null && result.b.avgInputLatencyMs != null
          ? [["Keyboard/mouse to screen", result.a.avgInputLatencyMs, result.b.avgInputLatencyMs, false, " ms", 1]]
          : []),
      ]
    : [];
  const same = a && b && keyId(a) === keyId(b);

  return (
    <section className="card px-6 py-5">
      <div className="mb-4 flex items-start gap-3">
        <GitCompare size={16} className="mt-0.5 shrink-0" color="var(--color-accent)" />
        <div>
          <h2 className="text-sm font-semibold">Before and after</h2>
          <p className="text-xs text-[var(--color-ink-3)]">
            Two groups of sessions side by side: by tag, setup (upscaler, mods), game version, Steam build or GPU driver. Lows are the
            group's own (all its frames together); loading screens are left out.
          </p>
        </div>
      </div>
      {!options.length ? (
        <div className="rounded-lg bg-[var(--color-raised)]/50 px-4 py-3 text-sm text-[var(--color-ink-2)]">
          Tag sessions on their session page (for example “RenoDX on” or “DLSS Quality”) to compare them here. Game
          versions, Steam builds and drivers show up by themselves once you have played on two of them.
        </div>
      ) : (
        <>
          <div className="flex flex-wrap items-center gap-3">
            <GroupSelect name="Before group" value={a} options={options} onChange={setA} color="var(--color-series-4)" />
            <ArrowRight size={16} className="shrink-0 text-[var(--color-ink-3)]" />
            <GroupSelect name="After group" value={b} options={options} onChange={setB} color="var(--metric-fps)" />
          </div>
          {error && <div className="mt-3 text-sm text-[var(--color-critical)]">{error}</div>}
          {same && <div className="mt-3 text-xs text-[var(--color-ink-3)]">Both sides are the same group: pick another one.</div>}
          {result && !same && (
            <div className="mt-4 grid grid-cols-[1fr_8rem_8rem_minmax(12rem,1.2fr)] gap-x-4 text-sm">
              <span className="pb-2" />
              <span className="flex items-center justify-end gap-1.5 pb-2 text-xs text-[var(--color-ink-2)]">
                <span className="h-2 w-2 rounded-full bg-[var(--color-series-4)]" /> Before
              </span>
              <span className="flex items-center justify-end gap-1.5 pb-2 text-xs text-[var(--color-ink-2)]">
                <span className="h-2 w-2 rounded-full bg-[var(--metric-fps)]" /> After
              </span>
              <span className="pb-2 text-xs text-[var(--color-ink-3)]">Change</span>
              {rows.map(([name, x, y, higher, unit, digits = 0]) => (
                <div key={name} className="contents">
                  <span className="border-t border-[var(--color-hairline)] py-2 text-[var(--color-ink-2)]">{name}</span>
                  <span className="tabular border-t border-[var(--color-hairline)] py-2 text-right">
                    {higher === "time" ? formatDuration(x) : num(x, digits)}
                    {x == null || higher === "time" ? "" : unit}
                  </span>
                  <span className="tabular border-t border-[var(--color-hairline)] py-2 text-right font-medium">
                    {higher === "time" ? formatDuration(y) : num(y, digits)}
                    {y == null || higher === "time" ? "" : unit}
                  </span>
                  <span className="tabular border-t border-[var(--color-hairline)] py-2 text-xs">
                    {higher === true || higher === false ? (
                      <Delta a={y} b={x} higherBetter={higher} unit={unit} digits={digits} />
                    ) : higher === null && unit && x != null && y != null ? (
                      <span className="text-[var(--color-ink-3)]">
                        {y - x > 0 ? "+" : ""}
                        {num(y - x, digits)}
                        {unit === "%" ? " points" : unit}
                      </span>
                    ) : (
                      <span className="text-[var(--color-ink-3)]" />
                    )}
                  </span>
                </div>
              ))}
              <div className="contents">
                <span className="border-t border-[var(--color-hairline)] py-2 text-[var(--color-ink-2)]">Mostly limited by</span>
                <span className="border-t border-[var(--color-hairline)] py-2 text-right text-xs">
                  <VerdictCell verdict={result.a.verdict} />
                </span>
                <span className="border-t border-[var(--color-hairline)] py-2 text-right text-xs">
                  <VerdictCell verdict={result.b.verdict} />
                </span>
                <span className="border-t border-[var(--color-hairline)] py-2" />
              </div>
            </div>
          )}
          {result && !same && (result.a.gameplayMs < 5 * 60_000 || result.b.gameplayMs < 5 * 60_000) && (
            <p className="mt-3 text-xs text-[var(--color-ink-3)]">
              One side has under 5 minutes of play: differences of a few percent can be chance.
            </p>
          )}
        </>
      )}
    </section>
  );
}
