import { useMemo, useState } from "react";
import TrendChart from "./TrendChart";
import { formatDuration } from "../lib/format";

/*
 * A game's trends over time: FPS, stutters per hour or PC latency, per
 * session or per day, with dashed markers where the game version, the GPU
 * driver or the game's setup (upscaler DLLs, mods) changed.
 */

/** Stutters per hour from less play than this are noise. */
const MIN_STUTTER_MS = 2 * 60_000;

const dayKey = (t) => new Date(t).toDateString();
const shortDate = (t) => new Date(t).toLocaleDateString(undefined, { day: "numeric", month: "short" });
const longDate = (t) => new Date(t).toLocaleDateString(undefined, { weekday: "short", day: "numeric", month: "short", year: "numeric" });

/** "DLSS 310.4" -> ["DLSS", "310.4"]; labels without a version keep the name. */
function splitLabel(label) {
  const i = label.lastIndexOf(" ");
  return i > 0 && /^\d/.test(label.slice(i + 1)) ? [label.slice(0, i), label.slice(i + 1)] : [label, null];
}

/** What changed from one point to the next, in words. */
function changesBetween(prev, cur) {
  if (!prev) return [];
  const out = [];
  if (prev.gameVersion && cur.gameVersion && prev.gameVersion !== cur.gameVersion) out.push(`Game ${prev.gameVersion} → ${cur.gameVersion}`);
  if (prev.gpuDriver && cur.gpuDriver && prev.gpuDriver !== cur.gpuDriver) out.push(`Driver ${prev.gpuDriver} → ${cur.gpuDriver}`);
  if (prev.setup && cur.setup) {
    const added = cur.setup.filter((l) => !prev.setup.includes(l));
    const removed = prev.setup.filter((l) => !cur.setup.includes(l));
    for (const label of added) {
      const [name, version] = splitLabel(label);
      const old = removed.findIndex((r) => splitLabel(r)[0] === name);
      if (old >= 0 && version) {
        out.push(`${name} ${splitLabel(removed[old])[1] ?? "?"} → ${version}`);
        removed.splice(old, 1);
      } else {
        out.push(`${label} added`);
      }
    }
    for (const label of removed) out.push(`${label} removed`);
  }
  return out;
}

function sessionPoint(s) {
  return {
    id: s.id,
    startedAt: s.startedAt,
    avgFps: s.avgFps,
    low1pctFps: s.low1pctFps,
    stuttersPerHour: s.gameplayMs >= MIN_STUTTER_MS ? ((s.stutterCount ?? 0) * 3_600_000) / s.gameplayMs : null,
    pcLatencyMs: s.avgPcLatencyMs,
    gameVersion: s.gameVersion,
    gpuDriver: s.gpuDriver,
    setup: s.setup,
    tooltipTitle: `${longDate(s.startedAt)} · ${formatDuration(s.durationMs)}`,
  };
}

/** Sessions of one day together, weighted by gameplay time. */
function dayPoint(day) {
  const weight = (s) => Math.max(1, s.gameplayMs);
  const avg = (key) => {
    const with_ = day.filter((s) => s[key] != null);
    const w = with_.reduce((t, s) => t + weight(s), 0);
    return w ? with_.reduce((t, s) => t + s[key] * weight(s), 0) / w : null;
  };
  const gameplay = day.reduce((t, s) => t + s.gameplayMs, 0);
  const stutters = day.reduce((t, s) => t + (s.stutterCount ?? 0), 0);
  const longest = day.reduce((a, b) => (b.durationMs > a.durationMs ? b : a));
  const last = day[day.length - 1];
  return {
    id: longest.id,
    startedAt: day[0].startedAt,
    avgFps: avg("avgFps"),
    low1pctFps: avg("low1pctFps"),
    stuttersPerHour: gameplay >= MIN_STUTTER_MS ? (stutters * 3_600_000) / gameplay : null,
    pcLatencyMs: avg("avgPcLatencyMs"),
    // Changes are read between the last session of one day and the next day.
    gameVersion: last.gameVersion,
    gpuDriver: last.gpuDriver,
    setup: last.setup,
    first: day[0],
    tooltipTitle: `${longDate(day[0].startedAt)} · ${day.length} session${day.length === 1 ? "" : "s"} · ${formatDuration(
      day.reduce((t, s) => t + s.durationMs, 0),
    )}`,
  };
}

function Segmented({ label, value, options, onChange }) {
  return (
    <div role="group" aria-label={label} className="flex rounded-lg bg-[var(--color-raised)]/60 p-0.5">
      {options.map(([key, text]) => (
        <button
          key={key}
          aria-pressed={value === key}
          onClick={() => onChange(key)}
          className={`rounded-md px-2.5 py-1 text-xs transition-colors ${
            value === key ? "bg-[var(--color-card)] font-medium text-[var(--color-ink)] shadow" : "text-[var(--color-ink-2)] hover:text-[var(--color-ink)]"
          }`}
        >
          {text}
        </button>
      ))}
    </div>
  );
}

export default function GameTrends({ sessions, onOpenSession }) {
  const [metric, setMetric] = useState("fps");
  const [perDay, setPerDay] = useState(false);

  // Oldest first, sessions with frame data only.
  const captured = useMemo(() => sessions.filter((s) => s.avgFps != null).reverse(), [sessions]);
  const days = useMemo(() => {
    const map = new Map();
    for (const s of captured) {
      const k = dayKey(s.startedAt);
      if (!map.has(k)) map.set(k, []);
      map.get(k).push(s);
    }
    return [...map.values()];
  }, [captured]);
  const canGroup = days.length >= 2 && days.length < captured.length;
  const byDay = perDay && canGroup;

  const points = useMemo(() => {
    const raw = byDay ? days.map(dayPoint) : captured.map(sessionPoint);
    return raw.map((p, i) => ({ ...p, changes: changesBetween(i > 0 ? raw[i - 1] : null, byDay ? { ...p, ...dayStart(p) } : p) }));
  }, [byDay, days, captured]);

  const hasLatency = points.filter((p) => p.pcLatencyMs != null).length >= 2;
  const shown = metric === "latency" && !hasLatency ? "fps" : metric;
  const sameDay = new Set(captured.map((s) => dayKey(s.startedAt))).size < captured.length;
  const formatX =
    !byDay && sameDay
      ? (p) => new Date(p.startedAt).toLocaleString(undefined, { day: "numeric", month: "short", hour: "numeric", minute: "2-digit" })
      : (p) => shortDate(p.startedAt);

  const config = {
    fps: {
      unit: "fps",
      series: [
        { key: "avgFps", label: "Average FPS", short: "avg", color: "var(--metric-fps)" },
        { key: "low1pctFps", label: "1% low", short: "1%", color: "var(--metric-frametime)" },
      ],
    },
    stutters: {
      unit: "/h",
      series: [{ key: "stuttersPerHour", label: "Stutters per hour", short: "", color: "var(--color-series-8)" }],
    },
    latency: {
      unit: "ms",
      series: [{ key: "pcLatencyMs", label: "PC latency", short: "", color: "var(--metric-latency)" }],
    },
  }[shown];
  // Points without this metric are left out; their changes move to the next point shown.
  const plotted = [];
  let carried = [];
  for (const p of points) {
    if (config.series.some((s) => p[s.key] != null)) {
      plotted.push(carried.length ? { ...p, changes: [...carried, ...p.changes] } : p);
      carried = [];
    } else {
      carried = [...carried, ...p.changes];
    }
  }

  return (
    <section className="card px-6 py-5">
      <div className="mb-4 flex flex-wrap items-start justify-between gap-3">
        <div>
          <h2 className="mb-1 text-sm font-semibold">Trends</h2>
          <p className="text-xs text-[var(--color-ink-3)]">
            {byDay ? "Each day's sessions together, weighted by play time" : "Each session"}, oldest to newest. Dashed lines mark a new game
            version, GPU driver or setup (upscaler, mods). Click a point to open {byDay ? "that day's longest session" : "it"}.
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Segmented
            label="Trend to show"
            value={shown}
            onChange={setMetric}
            options={[["fps", "FPS"], ["stutters", "Stutters"], ...(hasLatency ? [["latency", "Latency"]] : [])]}
          />
          {canGroup && (
            <Segmented
              label="Points"
              value={byDay ? "day" : "session"}
              onChange={(v) => setPerDay(v === "day")}
              options={[["session", "Per session"], ["day", "Per day"]]}
            />
          )}
        </div>
      </div>
      {plotted.length >= 2 ? (
        <TrendChart points={plotted} onSelect={(p) => onOpenSession(p.id)} unit={config.unit} formatX={formatX} series={config.series} />
      ) : (
        <div className="py-8 text-center text-sm text-[var(--color-ink-3)]">
          {shown === "stutters"
            ? "Stutters per hour appear after two sessions with at least two minutes of play."
            : "The trend appears after two sessions with frame data."}
        </div>
      )}
    </section>
  );
}

/** A day compared with the day before: its first session's state. */
function dayStart(p) {
  return p.first ? { gameVersion: p.first.gameVersion, gpuDriver: p.first.gpuDriver, setup: p.first.setup } : {};
}
