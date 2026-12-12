import { useEffect, useMemo, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { Eye, EyeOff, FolderPlus, Gamepad2, LayoutGrid, List, Plus, RefreshCw, Search, SearchX, X } from "lucide-react";

import EmptyState, { EmptyAction } from "../components/EmptyState";
import GameNameDialog from "../components/GameNameDialog";

import GameCover from "../components/GameCover";
import StoreBadge, { STORES } from "../components/StoreBadge";
import { formatDuration, formatWhen } from "../lib/format";
import { addGame, guessGameName, rescanLibrary, setGameIgnored, setLibraryFolders } from "../services/app";

function FilterChip({ active, color, label, count, onClick }) {
  return (
    <button
      onClick={onClick}
      className={`flex items-center gap-2 rounded-full border px-3 py-1 text-xs transition-colors ${
        active
          ? "border-[var(--color-axis)] bg-[var(--color-raised)] text-[var(--color-ink)]"
          : "border-transparent text-[var(--color-ink-2)] hover:bg-[var(--color-raised)]/60"
      }`}
    >
      {color && <span className="h-2 w-2 rounded-full" style={{ background: color }} />}
      {label}
      <span className="tabular text-[var(--color-ink-3)]">{count}</span>
    </button>
  );
}

function LibraryFolders({ folders, onChange, onError }) {
  async function add() {
    const picked = await open({ directory: true, multiple: false, title: "Folder that contains game folders" });
    if (!picked) return;
    try {
      await setLibraryFolders([...folders, picked]);
      onChange();
    } catch (e) {
      onError(String(e));
    }
  }
  async function remove(folder) {
    try {
      await setLibraryFolders(folders.filter((f) => f !== folder));
      onChange();
    } catch (e) {
      onError(String(e));
    }
  }
  return (
    <section className="card px-5 py-4">
      <div className="flex items-center justify-between">
        <div>
          <h2 className="text-sm font-semibold uppercase tracking-wider text-[var(--color-ink-3)]">Library folders</h2>
          <p className="mt-1 text-xs text-[var(--color-ink-2)]">
            For games outside a store: every subfolder becomes a game. Store-registered games in these folders keep their store.
          </p>
        </div>
        <button
          onClick={add}
          className="flex items-center gap-2 rounded-lg bg-[var(--color-raised)] px-3 py-2 text-sm hover:bg-[var(--color-axis)]"
        >
          <FolderPlus size={16} color="var(--color-accent)" /> Add folder
        </button>
      </div>
      {folders.length > 0 && (
        <div className="mt-3 flex flex-wrap gap-2">
          {folders.map((f) => (
            <span key={f} className="flex items-center gap-2 rounded-lg bg-[var(--color-raised)] py-1.5 pl-3 pr-1.5 text-sm">
              {f}
              <button
                onClick={() => remove(f)}
                className="rounded p-0.5 text-[var(--color-ink-3)] hover:bg-[var(--color-axis)] hover:text-[var(--color-ink)]"
                title="Remove folder"
              >
                <X size={14} />
              </button>
            </span>
          ))}
        </div>
      )}
    </section>
  );
}

const SORTS = {
  recent: { label: "Recently played", compare: (a, b) => (b.lastPlayed ?? 0) - (a.lastPlayed ?? 0) || a.name.localeCompare(b.name) },
  played: { label: "Most played", compare: (a, b) => b.totalMs - a.totalMs || a.name.localeCompare(b.name) },
  name: { label: "Name", compare: (a, b) => a.name.localeCompare(b.name) },
};

function GameCard({ game, playing, onOpen, onToggleIgnored }) {
  return (
    <div className="group relative min-w-0">
    <button onClick={() => onOpen(game.id)} className="flex w-full min-w-0 flex-col gap-2.5 text-left">
      <div className="relative transition-transform duration-200 group-hover:-translate-y-1">
        <GameCover
          game={game}
          className={`shadow-lg ring-1 transition-shadow group-hover:shadow-2xl ${
            playing ? "ring-2 ring-[var(--color-good)]" : "ring-white/5 group-hover:ring-white/20"
          } ${game.ignored ? "opacity-40" : ""}`}
        />
        {playing && (
          <span className="absolute left-2 top-2 flex items-center gap-1.5 rounded-full bg-black/70 px-2 py-0.5 text-[10px] font-semibold uppercase tracking-wider text-white backdrop-blur">
            <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-[var(--color-good)]" /> Playing
          </span>
        )}
        {game.avgFps != null && (
          <span className="tabular absolute bottom-2 right-2 rounded-md bg-black/70 px-1.5 py-0.5 text-[11px] font-semibold text-white backdrop-blur">
            {game.avgFps.toFixed(0)} <span className="font-normal text-white/70">fps</span>
          </span>
        )}
      </div>
      <div className="min-w-0 px-0.5">
        <div className="truncate text-sm font-medium" title={game.name}>{game.name}</div>
        <div className="truncate text-xs text-[var(--color-ink-3)]">
          {game.totalMs ? `${formatDuration(game.totalMs)} · ${formatWhen(game.lastPlayed)}` : game.installed ? "Not played yet" : "Uninstalled"}
        </div>
      </div>
    </button>
    {/* Beside the card button (a button cannot hold another one), over the cover's corner. */}
    <button
      onClick={() => onToggleIgnored(game)}
      title={game.ignored ? "Log this game again" : "Never log this game (launchers, tools)"}
      aria-label={game.ignored ? `Track ${game.name} again` : `Ignore ${game.name}`}
      className={`absolute right-2 top-2 flex items-center gap-1 rounded-full bg-black/70 px-2 py-1 text-[11px] font-medium text-white backdrop-blur transition-opacity hover:bg-black/90 focus-visible:opacity-100 ${
        game.ignored ? "opacity-100" : "opacity-0 group-hover:opacity-100"
      }`}
    >
      {game.ignored ? <Eye size={12} /> : <EyeOff size={12} />}
      {game.ignored ? "Track" : "Ignore"}
    </button>
    </div>
  );
}

export default function Games({ games, folders, scanInfo, onChanged, onOpen, live = [] }) {
  const [view, setView] = useState("grid");
  const [sort, setSort] = useState("recent");
  const [query, setQuery] = useState("");
  const [store, setStore] = useState("all");
  const [showIgnored, setShowIgnored] = useState(false);
  const [undo, setUndo] = useState(null);
  const [error, setError] = useState(null);
  const [scanning, setScanning] = useState(false);
  // Adding a game by its exe: { path, name } while the name dialog is open.
  const [adding, setAdding] = useState(null);

  async function pickGameExe() {
    try {
      const path = await open({
        title: "Pick the game's .exe",
        multiple: false,
        directory: false,
        filters: [{ name: "Programs", extensions: ["exe"] }],
      });
      if (typeof path === "string") setAdding({ path, name: await guessGameName(path) });
    } catch (e) {
      setError(String(e));
    }
  }

  // Counts follow the ignored toggle so the chips match the list.
  const listed = games.filter((g) => showIgnored || !g.ignored);
  const counts = useMemo(() => {
    const c = {};
    for (const g of listed) c[g.store] = (c[g.store] ?? 0) + 1;
    return c;
  }, [listed]);

  const visible = games
    .filter(
      (g) =>
        (store === "all" || g.store === store) &&
        (showIgnored || !g.ignored) &&
        g.name.toLowerCase().includes(query.trim().toLowerCase()),
    )
    .sort(SORTS[sort].compare);
  const playing = new Set(live.filter((l) => l.confirmed).map((l) => l.gameId));

  async function toggleIgnored(game) {
    try {
      await setGameIgnored(game.id, !game.ignored);
      // Ignored games leave the list: offer the way back for a few seconds.
      setUndo(game.ignored ? null : game);
      onChanged();
    } catch (e) {
      setError(String(e));
    }
  }
  useEffect(() => {
    if (!undo) return;
    const timer = setTimeout(() => setUndo(null), 8000);
    return () => clearTimeout(timer);
  }, [undo]);

  const clearFilters = () => {
    setQuery("");
    setStore("all");
    setShowIgnored(true);
  };
  const NoMatch = () =>
    games.length ? (
      <EmptyState
        compact
        icon={SearchX}
        color="var(--color-ink-2)"
        title="No games match"
        text={query.trim() ? `Nothing found for "${query.trim()}".` : "Nothing in this view."}
        action={<EmptyAction onClick={clearFilters}>Show all games</EmptyAction>}
      />
    ) : (
      <EmptyState
        compact
        icon={Gamepad2}
        color="var(--color-series-1)"
        title={scanInfo ? "No installed games found" : "Looking for games…"}
        text={
          scanInfo
            ? "SessionScope checks Steam, Epic, GOG, EA, Ubisoft and Xbox. Games from anywhere else are found once you add their folder below, or simply when they run."
            : "Checking Steam, Epic, GOG, EA, Ubisoft and Xbox."
        }
        action={scanInfo ? <EmptyAction onClick={rescan}>Scan again</EmptyAction> : undefined}
      />
    );

  async function rescan() {
    setScanning(true);
    await rescanLibrary();
    setTimeout(() => setScanning(false), 1500);
  }

  return (
    <div className="mx-auto flex max-w-5xl flex-col gap-6">
      <header className="flex items-end justify-between">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">Games</h1>
          <p className="mt-1 text-sm text-[var(--color-ink-2)]">
            {scanInfo
              ? // The same count as Home's "Games watched": installed and not ignored.
                `${games.filter((g) => g.installed && !g.ignored).length} games watched${
                  games.some((g) => g.ignored) ? ` · ${games.filter((g) => g.ignored).length} ignored` : ""
                } · scanned ${formatWhen(scanInfo.finishedAt)} in ${scanInfo.durationMs} ms`
              : "Scanning your stores…"}
          </p>
        </div>
        <div className="flex gap-2">
          <button
            onClick={pickGameExe}
            title="Track a game no store knows (an emulator, a game from a folder) by its .exe"
            className="flex items-center gap-2 rounded-lg bg-[var(--color-raised)] px-3 py-2 text-sm hover:bg-[var(--color-axis)]"
          >
            <Plus size={16} color="var(--color-accent)" /> Add a game
          </button>
          <button
            onClick={rescan}
            className="flex items-center gap-2 rounded-lg bg-[var(--color-raised)] px-3 py-2 text-sm hover:bg-[var(--color-axis)]"
          >
            <RefreshCw size={16} className={scanning ? "animate-spin" : ""} color="var(--color-accent)" /> Rescan
          </button>
        </div>
      </header>
      {adding && (
        <GameNameDialog
          title="Add a game"
          text={`Sessions are logged whenever ${adding.path} runs.`}
          initialName={adding.name}
          confirmLabel="Add game"
          onConfirm={async (name) => {
            await addGame(adding.path, name);
            onChanged();
          }}
          onClose={() => setAdding(null)}
        />
      )}

      {undo && (
        <div role="status" className="flex items-center justify-between rounded-lg bg-[var(--color-raised)] px-4 py-2 text-sm">
          <span>
            <EyeOff size={14} className="mr-2 inline align-[-2px] text-[var(--color-ink-3)]" />
            {undo.name} is ignored: it won't be logged and is hidden here.
          </span>
          <button
            onClick={async () => {
              const game = undo;
              setUndo(null);
              try {
                await setGameIgnored(game.id, false);
                onChanged();
              } catch (e) {
                setError(String(e));
              }
            }}
            className="rounded-md px-2.5 py-1 text-xs font-medium text-[var(--color-accent)] hover:bg-[var(--color-axis)]"
          >
            Undo
          </button>
        </div>
      )}

      {error && (
        <div className="flex items-center justify-between rounded-lg bg-[var(--color-raised)] px-4 py-2 text-sm">
          <span>
            <span style={{ color: "var(--color-critical)" }}>●</span> {error}
          </span>
          <button onClick={() => setError(null)} className="text-[var(--color-ink-3)] hover:text-[var(--color-ink)]">
            <X size={14} />
          </button>
        </div>
      )}

      <section className="card px-5 py-4">
        <div className="flex flex-wrap items-center gap-3">
          <div className="flex flex-1 items-center gap-2 rounded-lg bg-[var(--color-raised)] px-3 py-2">
            <Search size={16} color="var(--color-ink-3)" />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Search games"
              className="w-full bg-transparent text-sm outline-none placeholder:text-[var(--color-ink-3)]"
            />
          </div>
          <select
            aria-label="Sort games"
            value={sort}
            onChange={(e) => setSort(e.target.value)}
            className="rounded-lg bg-[var(--color-raised)] px-3 py-2 text-xs text-[var(--color-ink)] outline-none"
          >
            {Object.entries(SORTS).map(([key, s]) => (
              <option key={key} value={key}>
                {s.label}
              </option>
            ))}
          </select>
          <div className="flex rounded-lg bg-[var(--color-raised)] p-0.5">
            {[
              ["grid", LayoutGrid, "Covers"],
              ["list", List, "List"],
            ].map(([id, Icon, title]) => (
              <button
                key={id}
                title={title}
                onClick={() => setView(id)}
                className={`rounded-md p-1.5 ${view === id ? "bg-[var(--color-axis)] text-[var(--color-ink)]" : "text-[var(--color-ink-3)] hover:text-[var(--color-ink)]"}`}
              >
                <Icon size={15} />
              </button>
            ))}
          </div>
          <button
            onClick={() => setShowIgnored(!showIgnored)}
            className="flex items-center gap-2 rounded-lg px-3 py-2 text-xs text-[var(--color-ink-2)] hover:bg-[var(--color-raised)]"
          >
            {showIgnored ? <Eye size={14} /> : <EyeOff size={14} />}
            {showIgnored ? "Hide ignored" : `Show ignored (${games.filter((g) => g.ignored).length})`}
          </button>
        </div>

        <div className="mt-3 flex flex-wrap gap-1">
          <FilterChip active={store === "all"} label="All" count={listed.length} onClick={() => setStore("all")} />
          {Object.entries(STORES)
            .filter(([key]) => counts[key])
            .map(([key, info]) => (
              <FilterChip
                key={key}
                active={store === key}
                color={info.color}
                label={info.label}
                count={counts[key]}
                onClick={() => setStore(key)}
              />
            ))}
        </div>

        {view === "grid" && (
          <div className="mt-5 grid grid-cols-[repeat(auto-fill,minmax(9.5rem,1fr))] gap-x-5 gap-y-6">
            {visible.map((g) => (
              <GameCard key={g.id} game={g} playing={playing.has(g.id)} onOpen={onOpen} onToggleIgnored={toggleIgnored} />
            ))}
          </div>
        )}
        {!visible.length && <NoMatch />}

        {view === "list" && <div className="mt-4">
          <div className="grid grid-cols-[1fr_7rem_6rem_7rem_8rem_4rem] gap-3 border-b border-[var(--color-hairline)] px-2 pb-2 text-xs text-[var(--color-ink-3)]">
            <span>Game</span>
            <span>Store</span>
            <span className="text-right">Sessions</span>
            <span className="text-right">Played</span>
            <span className="text-right">Last played</span>
            <span />
          </div>
          {visible.map((g) => (
            <div
              key={g.id}
              className="group grid grid-cols-[1fr_7rem_6rem_7rem_8rem_4rem] items-center gap-3 rounded-lg border-b border-[var(--color-hairline)] px-2 py-2.5 last:border-b-0 hover:bg-[var(--color-raised)]/40"
            >
              <div className={`min-w-0 cursor-pointer ${g.ignored ? "opacity-50" : ""}`} onClick={() => onOpen(g.id)}>
                <div className="truncate text-sm font-medium hover:text-[var(--color-accent)]" title={g.name}>
                  {g.name}
                  {g.ignored && <span className="ml-2 text-xs text-[var(--color-ink-3)]">ignored</span>}
                  {!g.installed && <span className="ml-2 text-xs text-[var(--color-ink-3)]">uninstalled</span>}
                </div>
                <div className="truncate text-xs text-[var(--color-ink-3)]" title={g.installDir}>
                  {g.installDir}
                </div>
              </div>
              <span>
                <StoreBadge store={g.store} />
              </span>
              <span className="tabular text-right text-sm">{g.sessionCount || "—"}</span>
              <span className="tabular text-right text-sm">{g.totalMs ? formatDuration(g.totalMs) : "—"}</span>
              <span className="text-right text-xs text-[var(--color-ink-2)]">{g.lastPlayed ? formatWhen(g.lastPlayed) : "—"}</span>
              <button
                onClick={() => toggleIgnored(g)}
                title={g.ignored ? "Log this game again" : "Never log this game"}
                className={`rounded-lg px-2.5 py-1 text-xs transition-opacity hover:bg-[var(--color-axis)] ${
                  g.ignored
                    ? "bg-[var(--color-raised)] text-[var(--color-ink)]"
                    : "text-[var(--color-ink-2)] opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
                }`}
              >
                {g.ignored ? "Track" : "Ignore"}
              </button>
            </div>
          ))}
        </div>}
      </section>

      <LibraryFolders folders={folders} onChange={onChanged} onError={setError} />
    </div>
  );
}
