import { useEffect, useMemo, useState } from "react";
import { fgDelayMs } from "../lib/fgDelay";
import { AlertTriangle, ArrowLeft, Archive, Cpu, Gauge, Layers, MonitorPlay, Save, Tag, Timer, TrendingDown, X, Zap } from "lucide-react";

import ConfirmDialog, { DeleteButton } from "../components/ConfirmDialog";
import ExportButton from "../components/ExportButton";
import FrameHistogram from "../components/FrameHistogram";
import GameCover from "../components/GameCover";
import StoreBadge from "../components/StoreBadge";
import UChart, { AXIS_SIZE, formatClock } from "../components/UChart";
import { formatDuration } from "../lib/format";
import { isLinux } from "../lib/platform";
import { allSessionTags, deleteSession, exportSession, getSessionDetail, setSessionNotes } from "../services/app";

const num = (v, d = 0) =>
  v == null ? "—" : v.toLocaleString(undefined, { minimumFractionDigits: d, maximumFractionDigits: d });
const longDate = (ms) =>
  new Date(ms).toLocaleString(undefined, { weekday: "short", day: "numeric", month: "short", hour: "numeric", minute: "2-digit" });

// Bottleneck classes: validated categorical set (aqua / orange / magenta / blue) + neutral.
/** Colour of a setup item's family (the dot; text stays ink). */
function setupColor(name) {
  if (name.startsWith("DLSS")) return "#76b900";
  if (name.startsWith("FSR") || name === "FidelityFX") return "#ed1c24";
  if (name.startsWith("XeSS")) return "#3b9cff";
  if (name.startsWith("RenoDX") || name.startsWith("ReShade")) return "#9a80fb";
  return "var(--color-ink-3)";
}

/** Upscalers, frame generation and mods the game loaded (read from its DLLs). */
function SetupChips({ setup }) {
  if (!setup) return null;
  return (
    <div className="mt-2 flex flex-wrap items-center gap-1.5" title="Read from the DLLs the game loaded during this session">
      {setup.length === 0 ? (
        <span className="text-xs text-[var(--color-ink-3)]">No upscaler or mod DLLs loaded</span>
      ) : (
        setup.map((item) => (
          <span
            key={`${item.name} ${item.version ?? ""}`}
            className="flex items-center gap-1.5 rounded-md bg-[var(--color-raised)] px-2 py-0.5 text-xs text-[var(--color-ink-2)]"
          >
            <span className="h-1.5 w-1.5 rounded-full" style={{ background: setupColor(item.name) }} />
            {item.name}
            {item.version && <span className="text-[var(--color-ink-3)]">{item.version}</span>}
          </span>
        ))
      )}
    </div>
  );
}

export const LIMITS = {
  gpu: { label: "GPU-limited", color: "var(--color-series-3)", text: "The graphics card was the limit: lower resolution, upscaling or GPU-heavy settings raise FPS." },
  cpu: { label: "CPU-limited", color: "var(--color-series-2)", text: "The game's CPU work set the pace while the GPU waited: lower CPU-heavy settings (crowds, draw distance, physics) or use frame generation." },
  both: { label: "CPU + GPU", color: "var(--color-series-5)", text: "The CPU and the GPU were both busy for the whole frame: the game is balanced on this PC, so easing only one of them gains little. Lower settings that load both, or use frame generation." },
  capped: { label: "Frame cap / V-Sync", color: "var(--color-series-1)", text: "Neither CPU nor GPU was fully busy: a frame-rate cap or V-Sync held the frame rate, so there is headroom." },
  mixed: { label: "Mixed", color: "var(--color-ink-3)", text: "No single limit: the load moved between CPU and GPU." },
};

/** "Hardware: Independent Flip" -> ["Independent", "Hardware flip"]: short enough for a tile. */
function presentModeParts(mode) {
  if (!mode) return ["—", undefined];
  const [kind, rest] = mode.includes(": ") ? mode.split(": ") : [undefined, mode];
  if (rest === "Flip") return [kind ?? "Flip", "Flip through the compositor"];
  if (rest.endsWith(" Flip")) return [rest.slice(0, -5), kind ? `${kind} flip` : "Flip"];
  return [rest, kind];
}

const gb = (mb) => (mb / 1024).toFixed(1);

/** "VRAM nearly full": shown after 30 s or more at 95 % of the GPU's memory,
 * with how many of the session's stutters came in that time. */
function VramNote({ full }) {
  if (!full) return null;
  const share = full.seconds / Math.max(1, full.playSeconds);
  // Stutters come more often while full than the rest of the time.
  const restSeconds = Math.max(1, full.playSeconds - full.seconds);
  const rateFull = full.stutters / Math.max(1, full.seconds);
  const rateRest = (full.stuttersTotal - full.stutters) / restSeconds;
  const worse = full.stutters >= 3 && rateFull > 2 * rateRest;
  const ratio = rateRest > 0 ? rateFull / rateRest : Infinity;
  return (
    <section className="card flex items-start gap-4 px-6 py-4">
      <span className="mt-0.5 flex shrink-0 items-center gap-1.5 rounded-md bg-[var(--color-warning)]/15 px-2 py-1 text-xs font-medium text-[var(--color-warning)]">
        <AlertTriangle size={13} /> VRAM nearly full
      </span>
      <div className="min-w-0 text-sm text-[var(--color-ink-2)]">
        <span className="text-[var(--color-ink)]">
          Video memory was 95% full or more for {formatDuration(full.seconds * 1000)} of play (
          {Math.max(1, Math.round(share * 100))}%), peaking at {gb(full.peakMb)} of {gb(full.totalMb)} GB.
        </span>{" "}
        {full.stuttersTotal > 0 && (
          <>
            {full.stutters} of the session's {full.stuttersTotal} stutters came in that time
            {worse ? `, ${ratio >= 10 ? "10+" : num(ratio)} times as often as the rest of the time` : ""}
            .{" "}
          </>
        )}
        {worse
          ? `When the memory runs out, ${isLinux ? "the driver" : "Windows"} moves textures to system memory and the game waits for them: lower the texture quality, or close other programs using the GPU.`
          : "Games often fill most of the memory on purpose; it only matters when stutters come with it."}
      </div>
    </section>
  );
}

function StatTile({ icon: Icon, color, label, value, unit, detail, detailTitle, text }) {
  return (
    <div className="card flex flex-col gap-2 px-4 py-3.5">
      <div className="flex items-center gap-2 text-xs text-[var(--color-ink-2)]">
        <Icon size={14} color={color} />
        {label}
      </div>
      <div
        className={`tabular font-semibold tracking-tight ${text ? "truncate pt-0.5 text-xl leading-8" : "text-2xl"}`}
        title={text ? value : undefined}
      >
        {value}
        {unit && <span className="ml-1 text-sm font-normal text-[var(--color-ink-3)]">{unit}</span>}
      </div>
      {detail && (
        <div className="truncate text-xs text-[var(--color-ink-3)]" title={detailTitle ?? detail}>
          {detail}
        </div>
      )}
    </div>
  );
}

/** Aligns per-second values onto a 0..n seconds axis (gaps stay null). */
function align(t, values, xs) {
  const byT = new Map();
  t.forEach((s, i) => byT.set(Math.round(s), values[i]));
  return xs.map((s) => byT.get(s) ?? null);
}

function quantile(values, q) {
  const v = values.filter((x) => x != null).sort((a, b) => a - b);
  return v.length ? v[Math.min(v.length - 1, Math.floor(v.length * q))] : null;
}

function Verdict({ verdict }) {
  const total = verdict.gpu + verdict.cpu + (verdict.both ?? 0) + verdict.capped + verdict.mixed;
  if (!verdict.main || !total) {
    return (
      <section className="card px-6 py-5 text-sm text-[var(--color-ink-2)]">
        Not enough rendering time with frame and GPU data for a bottleneck verdict.
      </section>
    );
  }
  const main = LIMITS[verdict.main];
  const parts = ["gpu", "cpu", "both", "capped", "mixed"].filter((k) => verdict[k] > 0);
  return (
    <section className="card px-6 py-5">
      <div className="flex items-baseline justify-between gap-4">
        <h2 className="text-sm font-semibold">
          Mostly{" "}
          {verdict.main === "capped"
            ? "held by a frame cap or V-Sync"
            : verdict.main === "both"
              ? "at the limit on both CPU and GPU"
              : main.label.replace("Mixed", "mixed")}
          <span className="ml-2 font-normal text-[var(--color-ink-3)]">
            {Math.round((verdict[verdict.main] / total) * 100)}% of {formatDuration(total * 1000)} rendering
          </span>
        </h2>
      </div>
      <div className="mt-4 flex h-3 w-full gap-0.5 overflow-hidden rounded-full">
        {parts.map((k) => (
          <div key={k} style={{ width: `${(verdict[k] / total) * 100}%`, background: LIMITS[k].color }} />
        ))}
      </div>
      <div className="mt-3 flex flex-wrap gap-x-5 gap-y-1 text-xs text-[var(--color-ink-2)]">
        {parts.map((k) => (
          <span key={k} className="flex items-center gap-2">
            <span className="h-2 w-2 rounded-full" style={{ background: LIMITS[k].color }} />
            {LIMITS[k].label}
            <span className="tabular text-[var(--color-ink)]">{Math.round((verdict[k] / total) * 100)}%</span>
          </span>
        ))}
      </div>
      <p className="mt-3 text-sm text-[var(--color-ink-2)]">{main.text}</p>
    </section>
  );
}

/** Thin strip under the timeline title: each second coloured by its limit. */
function LimitStrip({ xs, limits, loading }) {
  const last = xs[xs.length - 1] || 1;
  return (
    <div style={{ marginLeft: AXIS_SIZE, marginRight: 12 }}>
      <svg viewBox={`0 0 ${last + 1} 1`} preserveAspectRatio="none" className="block h-2.5 w-full overflow-hidden rounded-full bg-[var(--color-raised)]">
        {limits.map((l, i) =>
          l ? (
            <rect key={i} x={xs[i]} y="0" width="1.05" height="1" fill={LIMITS[l].color} />
          ) : loading[i] ? (
            <rect key={i} x={xs[i]} y="0" width="1.05" height="1" fill="var(--color-axis)" />
          ) : null,
        )}
      </svg>
    </div>
  );
}

function ChartBlock({ title, children, note }) {
  return (
    <div className="border-t border-[var(--color-hairline)] pt-4 first:border-t-0 first:pt-0">
      <div className="mb-1 flex items-baseline justify-between">
        <h3 className="text-xs font-semibold uppercase tracking-wider text-[var(--color-ink-2)]">{title}</h3>
        {note && <span className="text-xs text-[var(--color-ink-3)]">{note}</span>}
      </div>
      {children}
    </div>
  );
}

/** Gameplay averages for the latency chart. PC latency: the game's input
 * sampling to the frame on screen (games with Reflex or XeLL markers).
 * Keyboard/mouse: an input to the frame it changed, seconds with input only. */
function latencyNote(session) {
  const parts = [];
  if (session.avgPcLatencyMs != null) parts.push(`PC latency ${num(session.avgPcLatencyMs)} ms on average`);
  if (session.avgInputLatencyMs != null) parts.push(`keyboard/mouse to screen ${num(session.avgInputLatencyMs)} ms`);
  return parts.length ? parts.join(" · ") : undefined;
}

function Timeline({ detail, compare }) {
  const s = detail.samples;
  const model = useMemo(() => {
    const lastThis = s.t.length ? Math.round(s.t[s.t.length - 1]) : 0;
    const lastOther = compare?.samples.t.length ? Math.round(compare.samples.t[compare.samples.t.length - 1]) : 0;
    const xs = Array.from({ length: Math.max(lastThis, lastOther) + 1 }, (_, i) => i);
    const a = (values) => align(s.t, values, xs);
    const stutterMarks = a(s.frameMaxMs.map((m, i) => (s.stutters[i] > 0 && !s.loading[i] ? m : null)));
    const loading = a(s.loading).map(Boolean);
    const fg = (detail.session.framesGenerated ?? 0) > 0;
    // Log scale from just under the fastest median to just over the worst
    // frame: even pacing and an 800 ms hitch both stay readable.
    const medians = s.frameP50Ms.filter((v) => v != null && v > 0);
    const ftBottom = medians.length ? Math.max(0.5, Math.min(...medians) * 0.7) : 1;
    const ftTop = Math.max(20, ...s.frameMaxMs.filter((v) => v != null)) * 1.3;
    const fpsSeries = [{ label: compare ? "This session" : "Presented FPS", color: "var(--metric-fps)", values: a(s.fps), unit: "fps" }];
    if (compare) {
      fpsSeries.push({
        label: `Compared (${new Date(compare.session.startedAt).toLocaleString(undefined, { day: "numeric", month: "short", hour: "numeric", minute: "2-digit" })})`,
        color: "var(--color-series-4)",
        values: align(compare.samples.t, compare.samples.fps, xs),
        unit: "fps",
      });
    } else if (fg && (s.renderedFps ?? []).some((v) => v != null)) {
      // DLSS Frame Generation: the game's own frames under the presented ones.
      fpsSeries.push({ label: "Rendered by the game", color: "var(--color-series-4)", values: a(s.renderedFps), unit: "fps" });
    } else if (fg) {
      fpsSeries.push({ label: "Displayed FPS", color: "var(--color-series-4)", values: a(s.displayedFps), unit: "fps" });
    }
    return {
      xs,
      limits: a(s.limit),
      loading,
      loadingSeconds: loading.filter(Boolean).length,
      // Restarts (a launcher hand-over is not marked); those within
      // 15 s of each other are one relaunch (game, launcher, game again).
      marks: (detail.events ?? [])
        .filter((e) => e.kind === "restart")
        .reduce((out, e) => {
          const x = Math.round(e.tS);
          if (!out.length || x - out[out.length - 1].last > 15) out.push({ x, last: x, label: "Game restarted" });
          else out[out.length - 1].last = x;
          return out;
        }, []),
      fps: fpsSeries,
      frametime: [
        { label: "Median frame", color: "var(--metric-frametime)", values: a(s.frameP50Ms), unit: "ms", digits: 1, fill: true },
        { label: "Slowest frame", color: "var(--metric-frametime)", values: a(s.frameMaxMs), unit: "ms", digits: 1, width: 1, dash: [3, 3] },
        { label: "Stutter", color: "var(--color-series-8)", values: stutterMarks, unit: "ms", digits: 1, points: 9 },
      ],
      ftRange: [ftBottom, ftTop],
      gpu: [{ label: "GPU load", color: "var(--metric-gpu)", values: a(s.gpuPct), unit: "%", fill: true }],
      cpu: [
        { label: "CPU total", color: "var(--metric-cpu)", values: a(s.cpuPct), unit: "%", fill: true },
        { label: "Busiest core", color: "var(--metric-cpu)", values: a(s.cpuMaxCorePct), unit: "%", width: 1, dash: [4, 3] },
      ],
      temp: [
        { label: "GPU", color: "var(--metric-temp)", values: a(s.gpuTempC), unit: "°C" },
        ...((s.cpuTempC ?? []).some((v) => v != null)
          ? [{ label: "CPU", color: "var(--metric-cpu)", values: a(s.cpuTempC), unit: "°C", dash: [4, 3] }]
          : []),
      ],
      memory: [
        { label: "VRAM", color: "var(--metric-vram)", values: a(s.vramUsedMb.map((v) => (v == null ? null : v / 1024))), unit: "GB", digits: 1 },
        { label: "RAM", color: "var(--metric-ram)", values: a(s.ramUsedMb.map((v) => (v == null ? null : v / 1024))), unit: "GB", digits: 1 },
      ],
      reads: (s.processReadMbps ?? []).some((v) => v != null)
        ? [{ label: "Data read", color: "var(--metric-reads)", values: a(s.processReadMbps), unit: "MB/s", digits: 1, fill: true }]
        : null,
      latency: [
        ...((s.pcLatencyMs ?? []).some((v) => v != null)
          ? [{ label: "PC latency", color: "var(--metric-latency)", values: a(s.pcLatencyMs), unit: "ms", digits: 1 }]
          : []),
        ...((s.inputLatencyMs ?? []).some((v) => v != null)
          ? [{ label: "Keyboard/mouse to screen", color: "var(--color-series-2)", values: a(s.inputLatencyMs), unit: "ms", digits: 1, points: 6 }]
          : []),
      ],
      stutterCount: stutterMarks.filter((v) => v != null).length,
    };
  }, [s, compare, detail.session.framesGenerated, detail.events]);

  if (!s.t.length) {
    return <section className="card px-6 py-8 text-sm text-[var(--color-ink-2)]">This session has no per-second data.</section>;
  }
  const pct = [0, 100];
  return (
    <section className="card flex flex-col gap-4 px-6 py-5">
      <div className="flex items-baseline justify-between">
        <h2 className="text-sm font-semibold">Timeline</h2>
        <span className="text-xs text-[var(--color-ink-3)]">
          {model.loadingSeconds > 0 && (
            <>
              <span className="mr-1.5 inline-block h-2.5 w-3.5 rounded-sm bg-[var(--color-axis)] align-[-1px]" />
              Loading and menus ({formatDuration(model.loadingSeconds * 1000)}), left out of the stats ·{" "}
            </>
          )}
          {model.marks.length > 0 && (
            <>
              <span className="mr-1.5 inline-block w-3.5 border-t border-dashed border-[var(--color-ink-3)] align-middle" />
              Game restarted at{" "}
              {model.marks
                .map((m) => formatClock(m.x))
                .join(", ")
                .replace(/, ([^,]*)$/, " and $1")}{" "}
              ·{" "}
            </>
          )}
          Hover any chart: all of them follow the same second.
        </span>
      </div>
      <div>
        <div className="mb-1.5 text-[11px] uppercase tracking-wider text-[var(--color-ink-3)]" style={{ marginLeft: AXIS_SIZE }}>
          Limit per second
        </div>
        <LimitStrip xs={model.xs} limits={model.limits} loading={model.loading} />
      </div>
      <ChartBlock title="Frames per second">
        <UChart x={model.xs} series={model.fps} syncKey="session" shade={model.loading} marks={model.marks} />
      </ChartBlock>
      <ChartBlock
        title="Frame time (ms, log scale)"
        note={model.stutterCount ? `${model.stutterCount} second${model.stutterCount === 1 ? "" : "s"} with stutters marked` : "No stutters"}
      >
        <UChart x={model.xs} series={model.frametime} syncKey="session" yRange={model.ftRange} shade={model.loading} marks={model.marks} log height={170} />
      </ChartBlock>
      <ChartBlock title="GPU load (%)">
        <UChart x={model.xs} series={model.gpu} syncKey="session" yRange={pct} height={110} shade={model.loading} marks={model.marks} />
      </ChartBlock>
      <ChartBlock title="CPU load (%)">
        <UChart x={model.xs} series={model.cpu} syncKey="session" yRange={pct} height={110} shade={model.loading} marks={model.marks} />
      </ChartBlock>
      <ChartBlock title={model.temp.length > 1 ? "Temperature (°C)" : "GPU temperature (°C)"}>
        <UChart x={model.xs} series={model.temp} syncKey="session" height={110} shade={model.loading} marks={model.marks} />
      </ChartBlock>
      {model.reads && (
        <ChartBlock title="Data read by the game (MB/s)" note="Disk or file cache; a burst just before a stutter can be a hint, not proof">
          <UChart x={model.xs} series={model.reads} syncKey="session" height={110} shade={model.loading} marks={model.marks} />
        </ChartBlock>
      )}
      {model.latency.length > 0 && (
        <ChartBlock title="Latency (ms)" note={latencyNote(detail.session)}>
          <UChart x={model.xs} series={model.latency} syncKey="session" height={110} shade={model.loading} marks={model.marks} />
        </ChartBlock>
      )}
      <ChartBlock title="Memory (GB)">
        <UChart x={model.xs} series={model.memory} syncKey="session" height={110} showXAxis shade={model.loading} marks={model.marks} />
      </ChartBlock>
    </section>
  );
}

const CAUSES = {
  reads: { label: "Read burst first", hint: "may have waited for data", color: "var(--metric-reads)" },
  common: { label: "No clue from reads", hint: "smooth play has bursts too", color: "var(--color-ink-3)" },
  quiet: { label: "No extra reads", hint: "something other than loading data", color: "var(--color-ink-3)" },
};

/** The worst runs of stuttering seconds, with what the game was reading. */
function Hitches({ detail }) {
  const rows = detail.hitches ?? [];
  if (!rows.length) return null;
  const worst = Math.max(...rows.map((r) => r.stutters));
  const more = detail.hitchTotal - rows.length;
  const reads = rows.some((r) => r.cause);
  const heads = ["At", "", "Stutters", "Slowest frame", "Usual", ...(reads ? ["Data read around it"] : [])];
  return (
    <section className="card px-6 py-5">
      <h2 className="mb-1 text-sm font-semibold">Worst hitches</h2>
      <p className="mb-3 text-xs text-[var(--color-ink-3)]">
        Stutters close together (within 3 s) form one hitch; the ones with the most stutters come first. Loading screens are
        left out.{" "}
        {reads
          ? `Each stutter is checked for a burst of data read in its own second or the 2 s before. That is a hint, not a measured cause: it only counts when at most a quarter of the smooth seconds have such a burst too${
              rows[0].readSmoothPct != null ? ` (${num(rows[0].readSmoothPct)}% here)` : ""
            }.`
          : "Sessions from SessionScope 1.2.0 on also show whether the game was reading data at each hitch."}
      </p>
      <div
        className={`grid overflow-x-auto gap-x-4 text-sm ${
          reads ? "grid-cols-[7rem_minmax(2rem,1fr)_4.5rem_6.5rem_5rem_minmax(12rem,2fr)]" : "grid-cols-[8rem_minmax(4rem,1fr)_5rem_7rem_5.5rem]"
        }`}
      >
        {heads.map((h, i) => (
          <span key={i} className={`pb-2 text-xs text-[var(--color-ink-3)] ${i >= 2 && i <= 4 ? "text-right" : ""}`}>
            {h}
          </span>
        ))}
        {rows.map((r) => {
          const cause = CAUSES[r.cause];
          const cell = "border-t border-[var(--color-hairline)] py-2";
          return (
            <div key={r.startS} className="contents">
              <span className={`tabular ${cell}`}>
                {formatClock(r.startS)}
                {r.endS > r.startS && <span className="text-[var(--color-ink-3)]">{` – ${formatClock(r.endS)}`}</span>}
              </span>
              <span className={`flex items-center ${cell}`}>
                <span
                  className="h-1.5 rounded-full"
                  style={{ width: `${Math.max(4, (r.stutters / worst) * 100)}%`, background: "var(--color-series-8)" }}
                />
              </span>
              <span className={`tabular text-right font-medium ${cell}`}>{r.stutters}</span>
              <span className={`tabular text-right ${cell}`}>{num(r.worstMs, 1)} ms</span>
              <span className={`tabular text-right text-[var(--color-ink-2)] ${cell}`}>{num(r.usualMs, 1)} ms</span>
              {reads && (
              <span className={`flex items-center gap-2 text-xs ${cell}`}>
                {cause ? (
                  <>
                    <span className="h-2 w-2 shrink-0 rounded-full" style={{ background: cause.color }} />
                    <span className="text-[var(--color-ink-2)]">
                      {cause.label}
                      {r.cause === "reads" && ` (${num(r.readPeakMbps)} MB/s)`}
                      <span className="text-[var(--color-ink-3)]">
                        {" "}
                        · {r.readStutters != null ? `${r.readStutters} of ${r.stutters} near a read burst · ` : ""}
                        {cause.hint}
                      </span>
                    </span>
                  </>
                ) : (
                  <span className="text-[var(--color-ink-3)]">—</span>
                )}
              </span>
              )}
            </div>
          );
        })}
      </div>
      {more > 0 && (
        <p className="mt-3 text-xs text-[var(--color-ink-3)]">
          {more} smaller hitch{more === 1 ? "" : "es"} not listed; the frame-time chart marks every one.
        </p>
      )}
    </section>
  );
}

export function Delta({ a, b, higherBetter, unit = "", digits = 0 }) {
  if (a == null || b == null || b === 0) return <span className="text-[var(--color-ink-3)]">—</span>;
  const diff = ((a - b) / Math.abs(b)) * 100;
  if (Math.abs(diff) < 1) return <span className="text-[var(--color-ink-3)]">same</span>;
  const better = higherBetter ? diff > 0 : diff < 0;
  return (
    <span style={{ color: better ? "var(--color-good)" : "var(--color-serious)" }}>
      {diff > 0 ? "▲" : "▼"} {Math.abs(diff).toFixed(0)}%{" "}
      <span className="text-[var(--color-ink-3)]">
        ({better ? "better" : "worse"}, {a - b > 0 ? "+" : ""}{num(a - b, digits)}
        {unit})
      </span>
    </span>
  );
}

function Compare({ detail, compare, onPick }) {
  const a = detail.session;
  const b = compare?.session;
  const rows = b
    ? [
        ["Average FPS", a.avgFps, b.avgFps, true, " fps"],
        ["1% low", a.low1pctFps, b.low1pctFps, true, " fps"],
        ["0.1% low", a.low01pctFps, b.low01pctFps, true, " fps"],
        ["99th percentile frame", a.p99FrameMs, b.p99FrameMs, false, " ms", 1],
        ["Stutters", a.stutterCount, b.stutterCount, false, ""],
        ["GPU load", a.avgGpuPct, b.avgGpuPct, null, "%"],
        ["Max GPU temperature", a.maxGpuTempC, b.maxGpuTempC, false, " °C"],
        ...(a.maxCpuTempC != null || b.maxCpuTempC != null
          ? [["Max CPU temperature", a.maxCpuTempC, b.maxCpuTempC, false, " °C"]]
          : []),
        ...(a.avgGpuPowerW != null || b.avgGpuPowerW != null
          ? [["GPU power", a.avgGpuPowerW, b.avgGpuPowerW, false, " W"]]
          : []),
      ]
    : [];
  return (
    <section className="card px-6 py-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h2 className="text-sm font-semibold">Compare</h2>
          <p className="text-xs text-[var(--color-ink-3)]">
            Another session of this game: shown on the FPS chart and the distribution.
          </p>
        </div>
        <select
          aria-label="Session to compare with"
          value={b?.id ?? ""}
          onChange={(e) => onPick(e.target.value ? Number(e.target.value) : null)}
          className="rounded-lg bg-[var(--color-raised)] px-3 py-2 text-sm outline-none"
        >
          <option value="">{detail.siblings.length ? "Pick a session…" : "No other sessions with frame data"}</option>
          {detail.siblings.map((s) => (
            <option key={s.id} value={s.id}>
              {longDate(s.startedAt)} · {formatDuration(s.durationMs)} · {num(s.avgFps)} fps
            </option>
          ))}
        </select>
      </div>
      {b && (
        <div className="mt-4 grid grid-cols-[1fr_7rem_7rem_minmax(12rem,1.2fr)] gap-x-4 text-sm">
          <span className="pb-2 text-xs text-[var(--color-ink-3)]" />
          <span className="flex items-center justify-end gap-1.5 pb-2 text-xs text-[var(--color-ink-2)]">
            <span className="h-2 w-2 rounded-full bg-[var(--metric-fps)]" /> This
          </span>
          <span className="flex items-center justify-end gap-1.5 pb-2 text-xs text-[var(--color-ink-2)]">
            <span className="h-2 w-2 rounded-full bg-[var(--color-series-4)]" /> Compared
          </span>
          <span className="pb-2 text-xs text-[var(--color-ink-3)]">Difference</span>
          {rows.map(([label, x, y, higher, unit, digits = 0]) => (
            <div key={label} className="contents">
              <span className="border-t border-[var(--color-hairline)] py-2 text-[var(--color-ink-2)]">{label}</span>
              <span className="tabular border-t border-[var(--color-hairline)] py-2 text-right font-medium">
                {num(x, digits)}
                {x == null ? "" : unit}
              </span>
              <span className="tabular border-t border-[var(--color-hairline)] py-2 text-right">
                {num(y, digits)}
                {y == null ? "" : unit}
              </span>
              <span className="tabular border-t border-[var(--color-hairline)] py-2 text-xs">
                {higher == null ? (
                  <span className="text-[var(--color-ink-3)]">{x != null && y != null ? `${x - y > 0 ? "+" : ""}${num(x - y, digits)}${unit === "%" ? " points" : unit}` : "—"}</span>
                ) : (
                  <Delta a={x} b={y} higherBetter={higher} unit={unit} digits={digits} />
                )}
              </span>
            </div>
          ))}
        </div>
      )}
    </section>
  );
}

function Notes({ session, onSaved }) {
  const [notes, setNotes] = useState(session.notes ?? "");
  const [tags, setTags] = useState(session.tags ?? []);
  const [draft, setDraft] = useState("");
  const [known, setKnown] = useState([]);
  const [saved, setSaved] = useState(true);

  useEffect(() => {
    allSessionTags().then(setKnown, () => {});
  }, []);

  const addTag = (t) => {
    const tag = t.trim();
    if (tag && !tags.includes(tag)) {
      setTags([...tags, tag]);
      setSaved(false);
    }
    setDraft("");
  };
  const save = () =>
    setSessionNotes(session.id, notes, tags).then(() => {
      setSaved(true);
      onSaved?.();
    });
  const suggestions = known.filter((k) => !tags.includes(k) && k.toLowerCase().includes(draft.toLowerCase())).slice(0, 6);

  return (
    <section className="card px-6 py-5">
      <div className="mb-3 flex items-center justify-between">
        <h2 className="text-sm font-semibold">Notes and tags</h2>
        <button
          onClick={save}
          disabled={saved}
          className="flex items-center gap-2 rounded-lg bg-[var(--color-accent)] px-3 py-1.5 text-xs font-medium text-white disabled:bg-[var(--color-raised)] disabled:text-[var(--color-ink-3)]"
        >
          <Save size={13} /> {saved ? "Saved" : "Save"}
        </button>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        {tags.map((t) => (
          <span key={t} className="flex items-center gap-1.5 rounded-full bg-[var(--color-raised)] py-1 pl-3 pr-1.5 text-xs">
            <Tag size={11} color="var(--color-accent)" />
            {t}
            <button
              onClick={() => {
                setTags(tags.filter((x) => x !== t));
                setSaved(false);
              }}
              className="rounded-full p-0.5 text-[var(--color-ink-3)] hover:bg-[var(--color-axis)] hover:text-[var(--color-ink)]"
            >
              <X size={11} />
            </button>
          </span>
        ))}
        <input
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" || e.key === ",") {
              e.preventDefault();
              addTag(draft);
            }
          }}
          placeholder="Add a tag (e.g. DLSS Quality, new driver)"
          className="min-w-56 flex-1 rounded-lg bg-transparent px-2 py-1 text-xs outline-none placeholder:text-[var(--color-ink-3)]"
        />
      </div>
      {draft && suggestions.length > 0 && (
        <div className="mt-2 flex flex-wrap gap-1.5">
          {suggestions.map((s) => (
            <button key={s} onClick={() => addTag(s)} className="rounded-full border border-[var(--color-hairline)] px-2.5 py-0.5 text-xs text-[var(--color-ink-2)] hover:text-[var(--color-ink)]">
              {s}
            </button>
          ))}
        </div>
      )}
      <textarea
        value={notes}
        onChange={(e) => {
          setNotes(e.target.value);
          setSaved(false);
        }}
        rows={3}
        placeholder="What did you change or notice? Settings, mods, driver, area of the game…"
        className="mt-3 w-full resize-y rounded-lg bg-[var(--color-raised)] px-3 py-2 text-sm outline-none placeholder:text-[var(--color-ink-3)]"
      />
    </section>
  );
}

export default function SessionPage({ sessionId, onBack, backLabel, onOpenGame }) {
  const [detail, setDetail] = useState(null);
  const [compareId, setCompareId] = useState(null);
  const [compare, setCompare] = useState(null);
  const [error, setError] = useState(null);
  const [confirming, setConfirming] = useState(false);

  useEffect(() => {
    getSessionDetail(sessionId).then(setDetail, (e) => setError(String(e)));
  }, [sessionId]);
  useEffect(() => {
    if (compareId == null) return setCompare(null);
    getSessionDetail(compareId).then(setCompare, (e) => setError(String(e)));
  }, [compareId]);

  if (error) return <div className="text-sm text-[var(--color-critical)]">{error}</div>;
  if (!detail) return null;
  const s = detail.session;
  const durationMs = (s.endedAt ?? Date.now()) - s.startedAt;
  const fg = (s.framesGenerated ?? 0) > 0;
  // The game's own frame rate: presents less generated frames.
  const renderedFps = fg && s.avgFps != null ? s.avgFps * (1 - s.framesGenerated / Math.max(1, s.framesPresented)) : null;
  const fgDelay = fgDelayMs(s.avgFps, renderedFps);
  const playHours = Math.max(0, durationMs - (s.loadingMs ?? 0)) / 3_600_000;
  const game = { id: s.gameId, name: s.gameName, store: s.store, coverPath: s.coverPath, artVersion: s.artVersion };

  return (
    <div className="mx-auto flex max-w-6xl flex-col gap-6">
      <header className="flex items-end gap-5">
        <button onClick={() => onOpenGame(s.gameId)} className="shrink-0" title={`Open ${s.gameName}`}>
          <GameCover game={game} className="w-20 shadow-lg ring-1 ring-white/10" />
        </button>
        <div className="min-w-0 flex-1">
          <button onClick={onBack} className="mb-2 flex items-center gap-1.5 text-xs text-[var(--color-ink-2)] hover:text-[var(--color-ink)]">
            <ArrowLeft size={14} /> {backLabel}
          </button>
          <h1 className="truncate text-2xl font-semibold tracking-tight" title={s.gameName}>{s.gameName}</h1>
          <div className="mt-1.5 flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-[var(--color-ink-2)]">
            <StoreBadge store={s.store} />
            <span>{longDate(s.startedAt)}</span>
            <span>· {formatDuration(durationMs)}</span>
            {(s.gameVersion || s.gameBuild) && (
              <span title="Game version (exe) and Steam build when the session started">
                · {[s.gameVersion && `v${s.gameVersion}`, s.gameBuild && `build ${s.gameBuild}`].filter(Boolean).join(" · ")}
              </span>
            )}
            {s.state === "interrupted" && <span>· interrupted</span>}
            {s.state === "active" && <span style={{ color: "var(--color-good)" }}>· running</span>}
          </div>
          <div className="mt-1 text-xs text-[var(--color-ink-3)]">
            {[s.gpuName, s.gpuDriver && `driver ${s.gpuDriver}`, s.cpuName, s.presentRuntime, s.presentMode].filter(Boolean).join(" · ")}
          </div>
          <SetupChips setup={s.setup} />
        </div>
        <ExportButton
          defaultName={`${s.gameName} ${new Date(s.startedAt).toISOString().slice(0, 16).replace("T", " ").replace(":", "-")}`}
          run={(path) => exportSession(s.id, path)}
          describe={(n) => (n ? `${n.toLocaleString()} seconds exported` : "Summary exported")}
        />
        <DeleteButton
          label="Delete session"
          disabled={s.endedAt == null}
          title={s.endedAt == null ? "A running session can be deleted once the game closes" : undefined}
          onClick={() => setConfirming(true)}
        />
      </header>
      {confirming && (
        <ConfirmDialog
          title="Delete this session?"
          text={`${s.gameName}, ${longDate(s.startedAt)} (${formatDuration(durationMs)}). Its stats, timeline, notes and tags are removed for good.`}
          confirmLabel="Delete session"
          onConfirm={() => deleteSession(s.id).then(onBack)}
          onClose={() => setConfirming(false)}
        />
      )}

      {s.captureStatus === "incomplete" && s.avgFps != null && (
        <section className="card flex items-center gap-2 px-6 py-4 text-sm text-[var(--color-ink-2)]">
          <AlertTriangle size={14} className="shrink-0" color="var(--color-warning)" />
          Frame data is incomplete: PresentMon lost some of this game's frames, so FPS, lows and stutters are unreliable.
        </section>
      )}
      {s.avgFps == null ? (
        <section className="card px-6 py-8 text-sm text-[var(--color-ink-2)]">
          No frame data for this session{s.captureStatus ? ` (${s.captureStatus})` : ""}. Hardware charts below still apply.
        </section>
      ) : (
        <div className="grid grid-cols-2 gap-4 lg:grid-cols-3 xl:grid-cols-[repeat(5,minmax(0,1fr))_minmax(0,1.45fr)]">
          <StatTile
            icon={Gauge}
            color="var(--metric-fps)"
            label="Average FPS"
            value={num(s.avgFps)}
            unit="fps"
            detail={renderedFps != null ? `${num(renderedFps)} fps rendered` : `${num(s.framesPresented)} frames`}
          />
          <StatTile
            icon={TrendingDown}
            color="var(--metric-frametime)"
            label="1% low"
            value={num(s.low1pctFps)}
            unit="fps"
            detail={s.loadingMs ? `${formatDuration(s.loadingMs)} loading and menus left out` : undefined}
          />
          <StatTile icon={TrendingDown} color="var(--metric-frametime)" label="0.1% low" value={num(s.low01pctFps)} unit="fps" />
          <StatTile icon={Timer} color="var(--metric-frametime)" label="99th pct frame" value={num(s.p99FrameMs, 1)} unit="ms" />
          <StatTile
            icon={Zap}
            color="var(--color-series-8)"
            label="Stutters"
            value={num(s.stutterCount)}
            detail={playHours >= 1 / 6 ? `${num((s.stutterCount ?? 0) / playHours)} per hour` : undefined}
          />
          {fg ? (
            <StatTile
              icon={Layers}
              color="var(--color-series-4)"
              label="Frame generation"
              value={num((s.framesGenerated / Math.max(1, s.framesPresented)) * 100)}
              unit="% generated"
              detail={
                renderedFps == null
                  ? `${num(s.framesDisplayed)} displayed`
                  : fgDelay != null
                    ? `renders ~${num(renderedFps)} fps · +${num(fgDelay)} ms delay`
                    : `game renders ~${num(renderedFps)} fps`
              }
              detailTitle={
                fgDelay != null
                  ? `The game renders about ${num(renderedFps)} fps. Frame generation holds each of those frames back for ${num(fgDelay, 1)} ms while the generated frame is shown first, so what you do reaches the screen at least that much later (the generation work adds a little more). Before and after with frame generation off shows what it costs in rendered frames.`
                  : undefined
              }
            />
          ) : (
            <StatTile
              icon={MonitorPlay}
              color="var(--color-accent)"
              label="Present mode"
              text
              value={presentModeParts(s.presentMode)[0]}
              detail={presentModeParts(s.presentMode)[1]}
            />
          )}
        </div>
      )}

      {s.timelinePruned ? (
        <section className="card flex items-center gap-4 px-6 py-5">
          <Archive size={20} color="var(--color-ink-2)" />
          <div className="text-sm text-[var(--color-ink-2)]">
            <span className="font-medium text-[var(--color-ink)]">Timeline removed by data retention.</span> The summary
            above and the frame-time distribution are kept; per-second charts are gone. Retention is set in Settings.
          </div>
        </section>
      ) : (
        <>
          <Verdict verdict={detail.verdict} />
          <VramNote full={detail.vramFull} />
          <Timeline detail={detail} compare={compare} />
          <Hitches detail={detail} />
        </>
      )}

      {detail.histogram && (
        <section className="card px-6 py-5">
          <h2 className="mb-1 text-sm font-semibold">Frame-time distribution</h2>
          <p className="mb-3 text-xs text-[var(--color-ink-3)]">
            Share of frames by frame time. A tall, narrow peak means even pacing.
            {compare?.histogram ? " The outline is the compared session." : ""}
          </p>
          <FrameHistogram histogram={detail.histogram} compare={compare?.histogram} />
        </section>
      )}

      <Compare detail={detail} compare={compare} onPick={setCompareId} />
      <Notes key={s.id} session={s} />

      <section className="card grid grid-cols-2 gap-x-8 gap-y-2 px-6 py-5 text-sm lg:grid-cols-4">
        {[
          ["GPU load", s.avgGpuPct, "%"],
          // Absent when the GPU was read through Windows (AMD, Intel).
          ...(s.avgGpuClockMhz != null ? [["GPU clock", s.avgGpuClockMhz, " MHz"]] : []),
          ...(s.avgGpuPowerW != null ? [["GPU power", s.avgGpuPowerW, " W"]] : []),
          ["Max GPU temp", s.maxGpuTempC, " °C"],
          ["CPU load", s.avgCpuPct, "%"],
          ["Busiest core", s.avgCpuMaxCorePct, "%"],
          ...(s.maxCpuTempC != null ? [["CPU temp avg / max", `${num(s.avgCpuTempC)} / ${num(s.maxCpuTempC)}`, " °C"]] : []),
          ["Game CPU", s.avgProcessCpuPct, "%"],
          ["CPU / GPU busy per frame", s.avgCpuBusyMs != null && s.avgGpuBusyMs != null ? `${num(s.avgCpuBusyMs, 1)} / ${num(s.avgGpuBusyMs, 1)}` : null, " ms"],
          ["Max VRAM", s.maxVramMb != null ? s.maxVramMb / 1024 : null, " GB", 1],
          ["Max RAM", s.maxRamMb != null ? s.maxRamMb / 1024 : null, " GB", 1],
          ["Game memory", s.maxProcessRamMb != null ? s.maxProcessRamMb / 1024 : null, " GB", 1],
          ["Executable", s.exeName, ""],
        ].map(([label, value, unit, digits]) => (
          <div key={label} className="flex flex-col">
            <span className="text-xs text-[var(--color-ink-3)]">{label}</span>
            <span className="tabular truncate">
              {value == null ? "—" : typeof value === "number" ? `${num(value, digits ?? 0)}${unit}` : `${value}${unit}`}
            </span>
          </div>
        ))}
      </section>
      <div className="flex items-center gap-2 text-xs text-[var(--color-ink-3)]">
        <Cpu size={12} /> Session #{s.id}
      </div>
    </div>
  );
}
