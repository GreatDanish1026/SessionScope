import { useEffect, useMemo, useState } from "react";
import { History, NotebookPen, Search, SearchX, ShieldAlert, Tag } from "lucide-react";

import EmptyState, { EmptyAction } from "../components/EmptyState";
import ExportButton from "../components/ExportButton";

import GameCover from "../components/GameCover";
import { formatDuration, formatWhen } from "../lib/format";
import { exportSessions, listSessions, onEvent } from "../services/app";

const num = (v) => (v == null ? "—" : v.toLocaleString(undefined, { maximumFractionDigits: 0 }));

export default function Sessions({ games, onOpen }) {
  const [sessions, setSessions] = useState(null);
  const [gameId, setGameId] = useState("");
  const [query, setQuery] = useState("");

  useEffect(() => {
    const load = () => listSessions(gameId ? Number(gameId) : null, 1000).then(setSessions, console.error);
    load();
    return onEvent("sessions-changed", load);
  }, [gameId]);

  const byId = useMemo(() => Object.fromEntries(games.map((g) => [g.id, g])), [games]);
  const played = games.filter((g) => g.sessionCount > 0).sort((a, b) => a.name.localeCompare(b.name));
  const q = query.trim().toLowerCase();
  if (sessions && !sessions.length && !gameId) {
    return (
      <div className="mx-auto flex max-w-5xl flex-col gap-6">
        <header>
          <h1 className="text-2xl font-semibold tracking-tight">Sessions</h1>
        </header>
        <EmptyState
          icon={History}
          color="var(--color-series-7)"
          title="Nothing logged yet"
          text="Every time you play, SessionScope keeps a session: how long, how smooth, and what held the frame rate back. Start a game and it shows up here when you quit."
        />
      </div>
    );
  }
  const visible = (sessions ?? []).filter(
    (s) => !q || s.gameName.toLowerCase().includes(q) || s.tags.some((t) => t.toLowerCase().includes(q)),
  );
  const totalMs = visible.reduce((sum, s) => sum + ((s.endedAt ?? s.startedAt) - s.startedAt), 0);

  return (
    <div className="mx-auto flex max-w-5xl flex-col gap-6">
      <header className="flex items-end justify-between gap-4">
        <div>
        <h1 className="text-2xl font-semibold tracking-tight">Sessions</h1>
        <p className="mt-1 text-sm text-[var(--color-ink-2)]">
          {visible.length} session{visible.length === 1 ? "" : "s"} · {formatDuration(totalMs)} played. Open one for its
          full timeline.
        </p>
        </div>
        <ExportButton
          label="Export all"
          defaultName={`SessionScope sessions ${new Date().toISOString().slice(0, 10)}`}
          run={exportSessions}
          describe={(n) => `${n.toLocaleString()} session${n === 1 ? "" : "s"} exported`}
        />
      </header>

      <section className="card px-5 py-4">
        <div className="flex flex-wrap items-center gap-3">
          <div className="flex flex-1 items-center gap-2 rounded-lg bg-[var(--color-raised)] px-3 py-2">
            <Search size={16} color="var(--color-ink-3)" />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Search by game or tag"
              className="w-full bg-transparent text-sm outline-none placeholder:text-[var(--color-ink-3)]"
            />
          </div>
          <select
            aria-label="Show sessions of"
            value={gameId}
            onChange={(e) => setGameId(e.target.value)}
            className="rounded-lg bg-[var(--color-raised)] px-3 py-2 text-sm outline-none"
          >
            <option value="">All games</option>
            {played.map((g) => (
              <option key={g.id} value={g.id}>
                {g.name}
              </option>
            ))}
          </select>
        </div>

        <div className="mt-4 flex flex-col">
          {visible.map((s) => {
            const game = byId[s.gameId] ?? { id: s.gameId, name: s.gameName, store: s.store };
            return (
              <button
                key={s.id}
                onClick={() => onOpen(s.id)}
                className="-mx-2 flex items-center gap-4 rounded-lg border-b border-[var(--color-hairline)] px-2 py-2.5 text-left last:border-b-0 hover:bg-[var(--color-raised)]/50"
              >
                <GameCover game={game} className="w-9 shrink-0 rounded-md" />
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2 truncate text-sm font-medium">
                    {s.gameName}
                    {s.hasNotes && <NotebookPen size={12} color="var(--color-ink-3)" />}
                  </div>
                  <div className="mt-0.5 flex flex-wrap items-center gap-x-2 text-xs text-[var(--color-ink-3)]">
                    {formatWhen(s.startedAt)}
                    {s.tags.map((t) => (
                      <span key={t} className="flex items-center gap-1 rounded-full bg-[var(--color-raised)] px-2 text-[11px] text-[var(--color-ink-2)]">
                        <Tag size={9} color="var(--color-accent)" />
                        {t}
                      </span>
                    ))}
                  </div>
                </div>
                {s.state === "interrupted" && (
                  <span className="flex items-center gap-1 text-xs text-[var(--color-ink-2)]">
                    <ShieldAlert size={13} color="var(--color-warning)" /> interrupted
                  </span>
                )}
                <div className="w-24 text-right">
                  {s.avgFps != null ? (
                    <>
                      <div className="tabular text-sm font-medium">
                        {num(s.avgFps)} <span className="text-xs font-normal text-[var(--color-ink-3)]">fps</span>
                      </div>
                      <div className="tabular text-xs text-[var(--color-ink-3)]">1% low {num(s.low1pctFps)}</div>
                    </>
                  ) : (
                    <div className="text-xs text-[var(--color-ink-3)]">{s.endedAt ? "no frame data" : ""}</div>
                  )}
                </div>
                <div className="tabular w-24 text-right text-xs text-[var(--color-ink-2)] whitespace-nowrap">
                  {s.stutterCount != null ? `${num(s.stutterCount)} stutter${s.stutterCount === 1 ? "" : "s"}` : ""}
                </div>
                <div className="tabular w-16 text-right text-sm">{s.endedAt ? formatDuration(s.endedAt - s.startedAt) : "running"}</div>
              </button>
            );
          })}
          {sessions && !visible.length && (
            <EmptyState
              compact
              icon={SearchX}
              color="var(--color-ink-2)"
              title="No sessions match"
              text={q ? `Nothing found for "${query.trim()}".` : "No sessions for this game."}
              action={
                <EmptyAction
                  onClick={() => {
                    setQuery("");
                    setGameId("");
                  }}
                >
                  Show all sessions
                </EmptyAction>
              }
            />
          )}
        </div>
      </section>
    </div>
  );
}
