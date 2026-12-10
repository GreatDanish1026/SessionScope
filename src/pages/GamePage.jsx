import { useEffect, useState } from "react";
import { ArrowLeft, Award, Clock, Gauge, History, Pencil, Play, TrendingDown, Zap } from "lucide-react";

import ConfirmDialog, { DeleteButton } from "../components/ConfirmDialog";
import EmptyState from "../components/EmptyState";
import GameNameDialog from "../components/GameNameDialog";
import GroupCompare from "../components/GroupCompare";

import GameCover, { artUrl } from "../components/GameCover";
import PlaytimeBars from "../components/PlaytimeBars";
import StoreBadge from "../components/StoreBadge";
import TrendChart from "../components/TrendChart";
import { formatDuration, formatWhen } from "../lib/format";
import { deleteGameHistory, getGameDetail, onEvent, renameGame } from "../services/app";

const num = (v, d = 0) =>
  v == null ? "—" : v.toLocaleString(undefined, { minimumFractionDigits: d, maximumFractionDigits: d });
const shortDate = (ms) => new Date(ms).toLocaleDateString(undefined, { day: "numeric", month: "short" });
const longDate = (ms) =>
  new Date(ms).toLocaleString(undefined, { weekday: "short", day: "numeric", month: "short", hour: "numeric", minute: "2-digit" });

function Hero({ game }) {
  // A store's art path can point at a file that is not there: fall back.
  const [failed, setFailed] = useState({});
  const hero = failed.hero ? null : artUrl(game.heroPath, game.artVersion);
  const logo = failed.logo ? null : artUrl(game.logoPath, game.artVersion);
  const fail = (key) => () => setFailed((f) => ({ ...f, [key]: true }));
  return (
    <div className="relative -mx-10 -mt-8 mb-2 h-72 overflow-hidden">
      {hero ? (
        <img src={hero} alt="" onError={fail("hero")} className="absolute inset-0 h-full w-full object-cover object-top" />
      ) : (
        <div
          className="absolute inset-0"
          style={{
            background:
              "radial-gradient(60rem 20rem at 20% 0%, color-mix(in oklab, var(--color-accent) 30%, transparent), transparent 70%), var(--color-panel)",
          }}
        />
      )}
      <div className="absolute inset-0 bg-gradient-to-t from-[var(--color-page)] via-[var(--color-page)]/40 to-transparent" />
      <div className="absolute inset-0 bg-gradient-to-r from-[var(--color-page)]/70 via-transparent to-transparent" />
      {logo && (
        <img
          src={logo}
          alt=""
          onError={fail("logo")}
          className="absolute right-12 top-10 max-h-28 max-w-[20rem] object-contain drop-shadow-[0_4px_20px_rgb(0_0_0/0.7)]"
        />
      )}
    </div>
  );
}

function StatTile({ icon: Icon, color, label, value, unit, detail }) {
  return (
    <div className="card flex flex-col gap-2 px-4 py-3.5">
      <div className="flex items-center gap-2 text-xs text-[var(--color-ink-2)]">
        <Icon size={14} color={color} />
        {label}
      </div>
      <div className="tabular text-2xl font-semibold tracking-tight">
        {value}
        {unit && <span className="ml-1 text-sm font-normal text-[var(--color-ink-3)]">{unit}</span>}
      </div>
      {detail && <div className="truncate text-xs text-[var(--color-ink-3)]">{detail}</div>}
    </div>
  );
}

function RankedSession({ kind, session, onOpen }) {
  if (!session) return null;
  const best = kind === "best";
  return (
    <button onClick={() => onOpen(session.id)} className="card flex items-center gap-4 px-5 py-4 text-left transition-colors hover:border-[var(--color-axis)]">
      <div
        className="grid h-10 w-10 shrink-0 place-items-center rounded-xl"
        style={{ background: best ? "rgb(10 172 35 / 0.15)" : "rgb(241 138 89 / 0.15)" }}
      >
        {best ? <Award size={18} color="var(--color-good)" /> : <TrendingDown size={18} color="var(--color-serious)" />}
      </div>
      <div className="min-w-0 flex-1">
        <div className="text-xs uppercase tracking-wider text-[var(--color-ink-3)]">
          {best ? "Best session" : "Weakest session"}
        </div>
        <div className="truncate text-sm">
          {longDate(session.startedAt)} · {formatDuration(session.durationMs)}
        </div>
      </div>
      <div className="text-right">
        <div className="tabular text-lg font-semibold">
          {num(session.avgFps)} <span className="text-xs font-normal text-[var(--color-ink-3)]">fps</span>
        </div>
        <div className="tabular text-xs text-[var(--color-ink-3)]">1% low {num(session.low1pctFps)}</div>
      </div>
    </button>
  );
}

function SessionTable({ detail, onOpen }) {
  const hasCpuTemp = detail.sessions.some((s) => s.maxCpuTempC != null);
  const marks = { [detail.bestSession]: "best", [detail.worstSession]: "weakest" };
  return (
    <div className="overflow-x-auto">
      <table className="w-full text-sm">
        <thead>
          <tr className="border-b border-[var(--color-hairline)] text-left text-xs text-[var(--color-ink-3)]">
            <th className="py-2 pr-3 font-normal">Session</th>
            <th className="py-2 pr-3 text-right font-normal">Length</th>
            <th className="py-2 pr-3 text-right font-normal">Avg FPS</th>
            <th className="py-2 pr-3 text-right font-normal">1% low</th>
            <th className="py-2 pr-3 text-right font-normal">0.1% low</th>
            <th className="py-2 pr-3 text-right font-normal">Stutters</th>
            <th className="py-2 pr-3 text-right font-normal">GPU</th>
            <th className="py-2 pr-3 text-right font-normal">GPU temp</th>
            {hasCpuTemp && <th className="py-2 pr-3 text-right font-normal">CPU temp</th>}
            <th className="py-2 font-normal">Present mode</th>
          </tr>
        </thead>
        <tbody>
          {detail.sessions.map((s) => (
            <tr key={s.id} onClick={() => onOpen(s.id)} className="cursor-pointer border-b border-[var(--color-hairline)] last:border-b-0 hover:bg-[var(--color-raised)]/40">
              <td className="py-2.5 pr-3">
                <div className="flex items-center gap-2">
                  {longDate(s.startedAt)}
                  {marks[s.id] && (
                    <span
                      className="rounded-full px-2 py-0.5 text-[10px] font-medium uppercase tracking-wider"
                      style={{
                        background: marks[s.id] === "best" ? "rgb(10 172 35 / 0.15)" : "rgb(241 138 89 / 0.15)",
                        color: marks[s.id] === "best" ? "var(--color-good)" : "var(--color-serious)",
                      }}
                    >
                      {marks[s.id]}
                    </span>
                  )}
                  {s.state === "interrupted" && <span className="text-xs text-[var(--color-ink-3)]">interrupted</span>}
                </div>
              </td>
              <td className="tabular py-2.5 pr-3 text-right">{formatDuration(s.durationMs)}</td>
              <td className="tabular py-2.5 pr-3 text-right font-medium">{num(s.avgFps)}</td>
              <td className="tabular py-2.5 pr-3 text-right">{num(s.low1pctFps)}</td>
              <td className="tabular py-2.5 pr-3 text-right">{num(s.low01pctFps)}</td>
              <td className="tabular py-2.5 pr-3 text-right">{s.stutterCount ?? "—"}</td>
              <td className="tabular py-2.5 pr-3 text-right">{s.avgGpuPct == null ? "—" : `${num(s.avgGpuPct)}%`}</td>
              <td className="tabular py-2.5 pr-3 text-right">{s.maxGpuTempC == null ? "—" : `${num(s.maxGpuTempC)} °C`}</td>
              {hasCpuTemp && (
                <td className="tabular py-2.5 pr-3 text-right">{s.maxCpuTempC == null ? "—" : `${num(s.maxCpuTempC)} °C`}</td>
              )}
              <td className="py-2.5 text-xs text-[var(--color-ink-2)]">
                {s.presentMode ?? (s.avgFps == null ? "no frame data" : "—")}
                {s.framesGenerated > 0 && <span className="ml-1.5 text-[var(--color-ink-3)]">· frame gen</span>}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export default function GamePage({ gameId, live, onBack, onOpenSession }) {
  const [detail, setDetail] = useState(null);
  const [error, setError] = useState(null);
  const [confirming, setConfirming] = useState(false);
  const [renaming, setRenaming] = useState(false);

  useEffect(() => {
    const load = () => getGameDetail(gameId).then(setDetail, (e) => setError(String(e)));
    load();
    const offs = [onEvent("sessions-changed", load), onEvent("art-changed", load), onEvent("library-changed", load)];
    return () => offs.forEach((off) => off());
  }, [gameId]);

  if (error) return <div className="text-sm text-[var(--color-critical)]">{error}</div>;
  if (!detail) return null;
  const { game, sessions } = detail;
  const playing = live.some((l) => l.gameId === game.id && l.confirmed);
  const byId = Object.fromEntries(sessions.map((s) => [s.id, s]));
  const captured = sessions.filter((s) => s.avgFps != null);
  // Several sessions on one day: label points with the time as well.
  const days = new Set(captured.map((s) => new Date(s.startedAt).toDateString()));
  const pointLabel =
    days.size < captured.length
      ? (p) => new Date(p.startedAt).toLocaleString(undefined, { day: "numeric", month: "short", hour: "numeric", minute: "2-digit" })
      : (p) => shortDate(p.startedAt);
  const trend = [...captured]
    .reverse()
    .map((s) => ({ ...s, tooltipTitle: `${longDate(s.startedAt)} · ${formatDuration(s.durationMs)}` }));

  return (
    <div className="mx-auto flex max-w-5xl flex-col gap-6">
      <Hero game={game} />

      <div className="-mt-40 relative flex items-end gap-6">
        <GameCover game={game} className="w-36 shrink-0 shadow-2xl ring-1 ring-white/10" />
        <div className="min-w-0 flex-1 pb-1">
          <button
            onClick={onBack}
            className="mb-3 flex items-center gap-1.5 text-xs text-[var(--color-ink-2)] hover:text-[var(--color-ink)]"
          >
            <ArrowLeft size={14} /> Games
          </button>
          <h1 className="flex items-center gap-2 text-3xl font-semibold tracking-tight">
            {game.name}
            {game.store === "manual" && (
              <button
                onClick={() => setRenaming(true)}
                title="Rename"
                className="rounded-md p-1.5 text-[var(--color-ink-3)] hover:bg-[var(--color-raised)] hover:text-[var(--color-ink)]"
              >
                <Pencil size={15} />
              </button>
            )}
          </h1>
          <div className="mt-2 flex flex-wrap items-center gap-3 text-sm text-[var(--color-ink-2)]">
            <StoreBadge store={game.store} />
            {playing && (
              <span className="flex items-center gap-1.5 text-xs font-medium" style={{ color: "var(--color-good)" }}>
                <span className="h-2 w-2 animate-pulse rounded-full bg-[var(--color-good)]" /> Playing now
              </span>
            )}
            <span>
              Last played {formatWhen(game.lastPlayed)}
              {detail.firstPlayed && ` · first logged ${shortDate(detail.firstPlayed)}`}
            </span>
          </div>
        </div>
        {sessions.length > 0 && (
          <DeleteButton label="Delete play history" onClick={() => setConfirming(true)} />
        )}
      </div>
      {renaming && (
        <GameNameDialog
          title="Rename game"
          initialName={game.name}
          onConfirm={async (name) => {
            await renameGame(game.id, name);
            setDetail((d) => ({ ...d, game: { ...d.game, name } }));
          }}
          onClose={() => setRenaming(false)}
        />
      )}
      {confirming && (
        <ConfirmDialog
          title={`Delete all ${game.name} sessions?`}
          text={`${sessions.length} session${sessions.length === 1 ? "" : "s"}, ${formatDuration(game.totalMs)} played. Stats, timelines, notes and tags are removed for good. The game stays in your library and new sessions are still logged.${playing ? " The running session is kept." : ""}`}
          confirmLabel="Delete history"
          onConfirm={() => deleteGameHistory(game.id)}
          onClose={() => setConfirming(false)}
        />
      )}

      {!sessions.length ? (
        <EmptyState
          icon={Play}
          title="Not played yet"
          text={`Launch ${game.name} and SessionScope logs it automatically: play time, FPS, lows, stutters and trends across sessions appear here.`}
        />
      ) : (
        <>
          <div className="grid grid-cols-2 gap-4 lg:grid-cols-3 xl:grid-cols-6">
            <StatTile icon={Clock} color="var(--color-accent)" label="Played" value={formatDuration(game.totalMs)} />
            <StatTile
              icon={History}
              color="var(--color-series-7)"
              label="Sessions"
              value={game.sessionCount}
              detail={`longest ${formatDuration(detail.longestMs)}`}
            />
            <StatTile icon={Gauge} color="var(--metric-fps)" label="Average FPS" value={num(game.avgFps)} unit="fps" />
            <StatTile icon={TrendingDown} color="var(--metric-frametime)" label="1% low" value={num(game.low1pctFps)} unit="fps" />
            <StatTile
              icon={Zap}
              color="var(--color-series-8)"
              label="Stutters"
              {...(detail.capturedMs >= 10 * 60_000
                ? { value: num(detail.stuttersPerHour), unit: "/ h" }
                : {
                    value: num(((detail.stuttersPerHour ?? 0) * (detail.capturedMs ?? 0)) / 3_600_000),
                    detail: `in ${formatDuration(detail.capturedMs)} of play`,
                  })}
            />
            <StatTile
              icon={Award}
              color="var(--color-good)"
              label="Frame data"
              value={formatDuration(detail.capturedMs)}
              detail={`of ${formatDuration(game.totalMs)} played`}
            />
          </div>

          <section className="card px-6 py-5">
            <h2 className="mb-1 text-sm font-semibold">FPS by session</h2>
            <p className="mb-4 text-xs text-[var(--color-ink-3)]">
              Average and 1% low of each session, oldest to newest. Hover for details.
            </p>
            {trend.length >= 2 ? (
              <TrendChart
                points={trend}
                onSelect={(p) => onOpenSession(p.id)}
                unit="fps"
                formatX={pointLabel}
                series={[
                  { key: "avgFps", label: "Average FPS", short: "avg", color: "var(--metric-fps)" },
                  { key: "low1pctFps", label: "1% low", short: "1%", color: "var(--metric-frametime)" },
                ]}
              />
            ) : (
              <div className="py-8 text-center text-sm text-[var(--color-ink-3)]">
                The trend appears after two sessions with frame data.
              </div>
            )}
          </section>

          {captured.length >= 2 && <GroupCompare gameId={game.id} />}

          <div className="grid gap-4 lg:grid-cols-2">
            <RankedSession kind="best" session={byId[detail.bestSession]} onOpen={onOpenSession} />
            <RankedSession kind="worst" session={byId[detail.worstSession]} onOpen={onOpenSession} />
          </div>

          <section className="card px-6 py-5">
            <h2 className="mb-1 text-sm font-semibold">Play time</h2>
            <p className="mb-4 text-xs text-[var(--color-ink-3)]">Per day, last 30 days.</p>
            <PlaytimeBars sessions={sessions} />
          </section>

          <section className="card px-6 py-5">
            <h2 className="mb-3 text-sm font-semibold">Sessions</h2>
            <SessionTable detail={detail} onOpen={onOpenSession} />
          </section>
        </>
      )}
    </div>
  );
}
