import { useEffect, useState } from "react";
import {
  Activity,
  CheckCircle2,
  Clock,
  Database,
  Gamepad2,
  Hourglass,
  Radar,
  ShieldAlert,
  ShieldCheck,
  XCircle,
} from "lucide-react";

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

function NowPlayingCard({ session, now }) {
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
        <CaptureNote session={session} />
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

function RecentSessions({ sessions }) {
  if (!sessions.length) {
    return <div className="px-1 py-6 text-sm text-[var(--color-ink-2)]">Sessions appear here after you play.</div>;
  }
  return (
    <div className="flex flex-col">
      {sessions.map((s) => (
        <div
          key={s.id}
          className="flex items-center gap-4 border-b border-[var(--color-hairline)] px-1 py-3 last:border-b-0"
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
        </div>
      ))}
    </div>
  );
}

function StatusRow({ ok, warn, icon: Icon, title, detail }) {
  const state = ok ? "good" : warn ? "warning" : "critical";
  const StateIcon = ok ? CheckCircle2 : warn ? ShieldAlert : XCircle;
  const label = ok ? "Ready" : warn ? "Needed later" : "Problem";
  return (
    <div className="flex items-center gap-3 py-2">
      <Icon size={16} color="var(--color-ink-3)" />
      <div className="min-w-0 flex-1 truncate text-sm">
        {title} <span className="text-[var(--color-ink-3)]">· {detail}</span>
      </div>
      <div className="flex shrink-0 items-center gap-1.5 text-xs" style={{ color: `var(--color-${state})` }}>
        <StateIcon size={14} />
        <span className="text-[var(--color-ink-2)]">{label}</span>
      </div>
    </div>
  );
}

export default function Home({ live, games, sessions, status }) {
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

      <section className="flex flex-col gap-3">
        {live.length ? live.map((s) => <NowPlayingCard key={s.gameId} session={s} now={now} />) : <EmptyNowPlaying />}
      </section>

      <section className="grid grid-cols-3 gap-4">
        <StatTile icon={Gamepad2} color="var(--color-series-1)" label="Games watched" value={installed} />
        <StatTile icon={Hourglass} color="var(--color-series-7)" label="Sessions logged" value={sessionCount} />
        <StatTile icon={Clock} color="var(--color-series-3)" label="Time played" value={formatDuration(totalMs)} />
      </section>

      <section className="card px-5 py-4">
        <h2 className="mb-2 text-sm font-semibold uppercase tracking-wider text-[var(--color-ink-3)]">Recent sessions</h2>
        <RecentSessions sessions={sessions} />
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
          <StatusRow
            ok={status.elevated}
            warn={!status.elevated}
            icon={status.elevated ? ShieldCheck : ShieldAlert}
            title="Administrator rights"
            detail={status.elevated ? "frame capture available" : "needed for frame capture (Stage 4 sets this up)"}
          />
        </section>
      )}
    </div>
  );
}
