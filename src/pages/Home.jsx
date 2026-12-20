import { useEffect, useState } from "react";
import {
  History,
  Activity,
  AlertTriangle,
  CheckCircle2,
  Clock,
  Database,
  Gamepad2,
  Hourglass,
  Radar,
  ShieldAlert,
  ShieldCheck,
  Thermometer,
  XCircle,
} from "lucide-react";
import { getCpuTempStatus } from "../services/app";

import EmptyState from "../components/EmptyState";
import TrackPrompt from "../components/TrackPrompt";
import Sparkline from "../components/Sparkline";
import StoreBadge from "../components/StoreBadge";
import { formatClock, formatDuration, formatTime, formatWhen } from "../lib/format";

function useNow(intervalMs = 1000) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), intervalMs);
    return () => clearInterval(id);
  }, [intervalMs]);
  return now;
}

function NowPlayingCard({ session, now, overlay }) {
  const state = !session.confirmed ? "Confirming launch…" : session.waitingToEnd ? "Closing…" : "Logging";
  return (
    <div
      className="relative overflow-hidden rounded-2xl p-[1px]"
      style={{
        background:
          "linear-gradient(120deg, var(--color-series-1), var(--color-series-7) 50%, var(--color-series-5))",
      }}
    >
      <div className="relative overflow-hidden rounded-2xl bg-[var(--color-card)] px-6 py-5">
        <div
          className="pointer-events-none absolute -right-20 -top-24 h-64 w-64 rounded-full opacity-25 blur-3xl"
          style={{ background: "var(--color-series-1)" }}
        />
        <div className="relative flex items-center gap-6">
          <div className="grid h-14 w-14 shrink-0 place-items-center rounded-xl bg-[var(--color-raised)]">
            <Gamepad2 size={28} color="var(--color-accent)" />
          </div>
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-2 text-xs font-medium uppercase tracking-wider text-[var(--color-ink-2)]">
              <span
                className="h-2 w-2 animate-pulse rounded-full"
                style={{ background: session.confirmed ? "var(--color-good)" : "var(--color-warning)" }}
              />
              {state}
            </div>
            <div className="mt-1 truncate text-2xl font-semibold tracking-tight">{session.name}</div>
            <div className="mt-1 truncate text-xs text-[var(--color-ink-3)]">
              {session.exe} · pid {session.pid} · since {formatTime(session.startedAt)}
            </div>
          </div>
          <div className="text-right">
            <div className="tabular text-4xl font-semibold tracking-tight">{formatClock(now - session.startedAt)}</div>
            <div className="mt-1 text-xs text-[var(--color-ink-3)]">session time</div>
          </div>
        </div>

        <div className="relative mt-5 grid grid-cols-[auto_1fr] items-end gap-6">
          <LiveNumbers session={session} />
          <Sparkline values={session.fpsHistory} />
        </div>
        <HardwareRow session={session} />
        <CaptureNote session={session} />
        <OverlayNote session={session} overlay={overlay} />
      </div>
    </div>
  );
}

const fmt = (v, digits = 0) => (v == null ? "—" : v.toFixed(digits));

function Metric({ label, value, unit, big, color }) {
  return (
    <div>
      <div className="flex items-center gap-1.5 text-[11px] uppercase tracking-wider text-[var(--color-ink-3)]">
        {color && <span className="h-2 w-2 rounded-full" style={{ background: color }} />}
        {label}
      </div>
      <div className={`tabular font-semibold tracking-tight ${big ? "text-5xl leading-none" : "text-xl"}`}>
        {value}
        {unit && <span className="ml-1 text-xs font-normal text-[var(--color-ink-3)]">{unit}</span>}
      </div>
    </div>
  );
}

function LiveNumbers({ session }) {
  return (
    <div className="flex items-end gap-6">
      <Metric big label="FPS now" color="var(--metric-fps)" value={fmt(session.fps)} />
      <div className="grid grid-cols-2 gap-x-5 gap-y-2">
        <Metric label="Average" value={fmt(session.avgFps)} unit="fps" />
        <Metric label="1% low" value={fmt(session.low1pctFps)} unit="fps" />
        <Metric label="Frame time p99" value={fmt(session.frameP99Ms, 1)} unit="ms" />
        <Metric label="Stutters" value={session.stutters ?? 0} />
      </div>
    </div>
  );
}

function HwTile({ label, color, value, unit, detail, meter }) {
  return (
    <div className="rounded-xl bg-[var(--color-raised)]/60 px-3.5 py-3">
      <div className="flex items-center gap-1.5 text-[11px] uppercase tracking-wider text-[var(--color-ink-3)]">
        <span className="h-2 w-2 rounded-full" style={{ background: color }} />
        {label}
      </div>
      <div className="mt-1 tabular text-xl font-semibold tracking-tight">
        {value}
        {unit && value !== "—" && <span className="ml-1 text-xs font-normal text-[var(--color-ink-3)]">{unit}</span>}
      </div>
      {meter != null && (
        <div className="mt-2 h-1 overflow-hidden rounded-full bg-[var(--color-grid)]">
          <div
            className="h-full rounded-full transition-[width] duration-700"
            style={{ width: `${Math.min(100, Math.max(0, meter))}%`, background: color }}
          />
        </div>
      )}
      {[].concat(detail ?? " ").map((line, i) => (
        <div key={i} className={`${i ? "" : "mt-1.5 "}truncate text-[11px] text-[var(--color-ink-3)] tabular`}>
          {line}
        </div>
      ))}
    </div>
  );
}

const gb = (mb) => (mb == null ? "—" : (mb / 1024).toFixed(1));

function HardwareRow({ session }) {
  const sys = session.system;
  if (!sys) return null;
  const gpu = sys.gpu ?? {};
  const proc = session.process ?? {};
  // Windows' own GPU counters (AMD, Intel) have no power draw; on Linux an
  // AMD APU's power is the whole chip's, so it has none either.
  const hasPower = sys.gpuSource === "NVML" || gpu.powerW != null;
  return (
    <div className="relative mt-5">
      <div className={`grid ${hasPower ? "grid-cols-6" : "grid-cols-5"} gap-3`}>
        <HwTile
          label="GPU"
          color="var(--metric-gpu)"
          value={fmt(gpu.pct)}
          unit="%"
          meter={gpu.pct}
          detail={gpu.clockMhz != null ? `${fmt(gpu.clockMhz)} MHz` : sys.gpuName ?? null}
        />
        <HwTile
          label="GPU temp"
          color="var(--metric-temp)"
          value={fmt(gpu.tempC)}
          unit="°C"
          meter={gpu.tempC != null ? (gpu.tempC / 90) * 100 : null}
          detail={gpu.fanPct != null ? `fan ${fmt(gpu.fanPct)}%` : null}
        />
        {hasPower && <HwTile label="GPU power" color="var(--metric-power)" value={fmt(gpu.powerW)} unit="W" />}
        <HwTile label="VRAM" color="var(--metric-vram)" value={gb(gpu.vramUsedMb)} unit="GB" />
        <HwTile
          label="CPU"
          color="var(--metric-cpu)"
          value={fmt(sys.cpuPct)}
          unit="%"
          meter={sys.cpuPct}
          detail={[
            sys.cpuTempC != null ? `${fmt(sys.cpuTempC)} °C · core ${fmt(sys.cpuMaxCorePct)}%` : `busiest core ${fmt(sys.cpuMaxCorePct)}%`,
            `game ${fmt(proc.cpuPct)}%`,
          ]}
        />
        <HwTile
          label="RAM"
          color="var(--metric-ram)"
          value={gb(sys.ramUsedMb)}
          unit="GB"
          detail={`game ${gb(proc.ramMb)} GB`}
        />
      </div>
      {session.gpuLimit && (
        <div className="mt-3 flex items-center gap-2 text-xs text-[var(--color-ink-2)]">
          <AlertTriangle size={14} color="var(--color-warning)" />
          GPU clocks held back: {session.gpuLimit}
        </div>
      )}
    </div>
  );
}

function OverlayNote({ session, overlay }) {
  const s = overlay?.settings;
  if (!s || !session.confirmed) return null;
  // Exclusive fullscreen ("Legacy" present modes) cannot show a separate window on top.
  const exclusive = /Legacy/i.test(session.presentMode ?? "");
  if (exclusive && s.enabled) {
    return (
      <div className="relative mt-3 flex items-center gap-2 text-xs text-[var(--color-ink-2)]">
        <AlertTriangle size={14} color="var(--color-warning)" />
        This game runs in exclusive fullscreen, where the overlay cannot appear. Switch it to borderless
        {overlay.rtssRunning ? ", or turn on RTSS output in Settings." : "."}
      </div>
    );
  }
  return (
    <div className="relative mt-3 text-xs text-[var(--color-ink-3)]">
      Overlay {s.enabled ? "on" : "off"} · <span className="tabular">{s.hotkey}</span> toggles it in game
    </div>
  );
}

function CaptureNote({ session }) {
  if (session.capture === "capturing") return null;
  const unavailable = session.capture === "unavailable";
  return (
    <div className="relative mt-3 flex items-center gap-2 text-xs text-[var(--color-ink-2)]">
      <ShieldAlert size={14} color={unavailable ? "var(--color-critical)" : "var(--color-warning)"} />
      {unavailable
        ? `Frame capture unavailable${session.captureDetail ? `: ${session.captureDetail}` : ""}`
        : session.captureDetail ?? "Waiting for frames…"}
    </div>
  );
}

function EmptyNowPlaying() {
  return (
    <div className="card flex items-center gap-5 px-6 py-6">
      <div className="grid h-14 w-14 shrink-0 place-items-center rounded-xl bg-[var(--color-raised)]">
        <Radar size={26} color="var(--color-ink-2)" />
      </div>
      <div>
        <div className="text-lg font-semibold">No game running</div>
        <div className="mt-0.5 text-sm text-[var(--color-ink-2)]">
          Launch a game and SessionScope picks it up within a few seconds.
        </div>
      </div>
    </div>
  );
}

function StatTile({ icon: Icon, color, label, value }) {
  return (
    <div className="card flex items-center gap-4 px-5 py-4">
      <div
        className="grid h-11 w-11 shrink-0 place-items-center rounded-xl"
        style={{ background: `color-mix(in oklab, ${color} 18%, transparent)` }}
      >
        <Icon size={22} color={color} />
      </div>
      <div>
        <div className="text-2xl font-semibold tracking-tight">{value}</div>
        <div className="text-xs text-[var(--color-ink-2)]">{label}</div>
      </div>
    </div>
  );
}

function RecentSessions({ sessions, onOpenSession }) {
  if (!sessions.length) {
    return (
      <EmptyState
        compact
        icon={History}
        color="var(--color-series-7)"
        title="No sessions yet"
        text="Start any game and play for a minute. When you quit, the session lands here with its FPS, lows, stutters and a full timeline."
      />
    );
  }
  return (
    <div className="flex flex-col">
      {sessions.map((s) => (
        <button
          key={s.id}
          onClick={() => onOpenSession?.(s.id)}
          className="-mx-2 flex items-center gap-4 rounded-lg border-b border-[var(--color-hairline)] px-3 py-3 text-left last:border-b-0 hover:bg-[var(--color-raised)]/50"
        >
          <div className="min-w-0 flex-1">
            <div className="truncate text-sm font-medium">{s.gameName}</div>
            <div className="mt-0.5 truncate text-xs text-[var(--color-ink-3)]">
              {formatWhen(s.startedAt)} · {s.exeName ?? "—"}
            </div>
          </div>
          <StoreBadge store={s.store} />
          <div className="w-28 text-right">
            {s.avgFps != null ? (
              <>
                <div className="tabular text-sm font-medium">
                  {s.avgFps.toFixed(0)} <span className="text-xs font-normal text-[var(--color-ink-3)]">fps</span>
                </div>
                <div className="tabular text-xs text-[var(--color-ink-3)]">1% low {s.low1pctFps?.toFixed(0) ?? "—"}</div>
              </>
            ) : (
              <div className="text-xs text-[var(--color-ink-3)]">{s.endedAt ? "no frame data" : ""}</div>
            )}
          </div>
          <div className="w-20 text-right text-sm tabular">
            {s.endedAt ? formatDuration(s.endedAt - s.startedAt) : "running"}
          </div>
          {s.state === "interrupted" && (
            <span className="flex items-center gap-1 text-xs text-[var(--color-ink-2)]">
              <ShieldAlert size={14} color="var(--color-warning)" /> interrupted
            </span>
          )}
        </button>
      ))}
    </div>
  );
}

/** Frame capture works elevated or through Performance Log Users membership. */
function CaptureRow({ settings, onOpenSettings }) {
  const rights = settings.captureRights;
  const ready = rights !== "none";
  return (
    <StatusRow
      ok={ready}
      warn={!ready}
      icon={ready ? ShieldCheck : ShieldAlert}
      title="Frame capture"
      warnLabel={settings.captureGroupPending ? "Sign-in needed" : "Setup needed"}
      detail={
        rights === "vulkan-layer"
          ? "SessionScope's Vulkan layer is installed; games need SESSIONSCOPE_LAYER=1 in their launch options"
          : rights === "elevated"
          ? "running as administrator"
          : rights === "perf-log-users"
            ? "allowed through Performance Log Users, no administrator rights needed"
            : settings.captureGroupPending
              ? "sign out of Windows and back in to finish setup"
              : "PresentMon needs Performance Log Users membership or administrator rights"
      }
      action={
        !ready && !settings.captureGroupPending ? (
          <button onClick={onOpenSettings} className="shrink-0 rounded-lg bg-[var(--color-raised)] px-2.5 py-1 text-xs hover:text-[var(--color-ink)]">
            Set up
          </button>
        ) : null
      }
    />
  );
}

/** CPU temperature is optional: "Off" is not a problem. */
function CpuTempRow({ onOpenSettings }) {
  const [status, setStatus] = useState(null);
  useEffect(() => {
    getCpuTempStatus().then(setStatus, console.error);
  }, []);
  if (!status || status.cpu === "other") return null;
  const ok = status.setUp && status.helper === "ok";
  if (ok) {
    return (
      <StatusRow ok icon={Thermometer} title="CPU temperature" detail={status.tempC != null ? `${Math.round(status.tempC)} °C now` : "recording"} />
    );
  }
  const problem = status.setUp && status.helper !== "waiting";
  return (
    <StatusRow
      warn
      icon={Thermometer}
      title="CPU temperature"
      warnLabel={problem ? "Check Settings" : "Optional"}
      detail={problem ? "the helper reported a problem" : status.setUp ? "starting" : "off: needs a one-time setup with administrator rights"}
      action={
        !status.setUp || problem ? (
          <button onClick={onOpenSettings} className="shrink-0 rounded-lg bg-[var(--color-raised)] px-2.5 py-1 text-xs hover:text-[var(--color-ink)]">
            Set up
          </button>
        ) : null
      }
    />
  );
}

function StatusRow({ ok, warn, icon: Icon, title, detail, warnLabel = "Action needed", action }) {
  const state = ok ? "good" : warn ? "warning" : "critical";
  const StateIcon = ok ? CheckCircle2 : warn ? ShieldAlert : XCircle;
  const label = ok ? "Ready" : warn ? warnLabel : "Problem";
  return (
    <div className="flex items-center gap-3 py-2">
      <Icon size={16} color="var(--color-ink-3)" />
      <div className="min-w-0 flex-1 truncate text-sm">
        {title} <span className="text-[var(--color-ink-3)]">· {detail}</span>
      </div>
      {action}
      <div className="flex shrink-0 items-center gap-1.5 text-xs" style={{ color: `var(--color-${state})` }}>
        <StateIcon size={14} />
        <span className="text-[var(--color-ink-2)]">{label}</span>
      </div>
    </div>
  );
}

export default function Home({ live, games, sessions, status, settings, overlay, onOpenSession, onOpenSettings }) {
  const now = useNow();
  const installed = games.filter((g) => g.installed && !g.ignored).length;
  const totalMs = games.reduce((sum, g) => sum + g.totalMs, 0);
  const sessionCount = games.reduce((sum, g) => sum + g.sessionCount, 0);

  return (
    <div className="mx-auto flex max-w-5xl flex-col gap-6">
      <header>
        <h1 className="text-2xl font-semibold tracking-tight">Home</h1>
        <p className="mt-1 text-sm text-[var(--color-ink-2)]">Every game you play is detected and logged automatically.</p>
      </header>

      <TrackPrompt />

      <section className="flex flex-col gap-3">
        {live.length ? live.map((s) => <NowPlayingCard key={s.gameId} session={s} now={now} overlay={overlay} />) : <EmptyNowPlaying />}
      </section>

      <section className="grid grid-cols-3 gap-4">
        <StatTile icon={Gamepad2} color="var(--color-series-1)" label="Games watched" value={installed} />
        <StatTile icon={Hourglass} color="var(--color-series-7)" label="Sessions logged" value={sessionCount} />
        <StatTile icon={Clock} color="var(--color-series-3)" label="Time played" value={formatDuration(totalMs)} />
      </section>

      <section className="card px-5 py-4">
        <h2 className="mb-2 text-sm font-semibold uppercase tracking-wider text-[var(--color-ink-3)]">Recent sessions</h2>
        <RecentSessions sessions={sessions} onOpenSession={onOpenSession} />
      </section>

      {status && (
        <section className="card px-5 py-3">
          <h2 className="mb-1 text-sm font-semibold uppercase tracking-wider text-[var(--color-ink-3)]">System</h2>
          <StatusRow
            ok={status.database.Ok !== undefined}
            icon={Database}
            title="Session database"
            detail={status.database.Ok ? `schema v${status.database.Ok.schemaVersion}` : status.database.Err}
          />
          <StatusRow
            ok={status.presentMon.verified}
            icon={Activity}
            title={`PresentMon ${status.presentMon.version}`}
            detail={status.presentMon.verified ? "verified" : status.presentMon.error}
          />
          {settings && (
            <>
              <CaptureRow settings={settings} onOpenSettings={onOpenSettings} />
              <CpuTempRow onOpenSettings={onOpenSettings} />
            </>
          )}
        </section>
      )}
    </div>
  );
}
