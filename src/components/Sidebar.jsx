import { Activity, ArrowUpCircle, Gamepad2, History, LayoutDashboard, Settings, Stethoscope } from "lucide-react";

import { isLinux } from "../lib/platform";

// PC checks are Windows' (power plan, Game Mode, HAGS...): none on Linux yet.
export const NAV = [
  { id: "home", label: "Home", icon: LayoutDashboard },
  { id: "games", label: "Games", icon: Gamepad2 },
  { id: "sessions", label: "Sessions", icon: History },
  ...(isLinux ? [] : [{ id: "checks", label: "PC checks", icon: Stethoscope }]),
  { id: "settings", label: "Settings", icon: Settings },
];

function Logo() {
  return (
    <div className="flex items-center gap-3 px-2">
      <div
        className="grid h-9 w-9 place-items-center rounded-xl"
        style={{
          background:
            "linear-gradient(135deg, var(--color-series-1), var(--color-series-7) 55%, var(--color-series-5))",
        }}
      >
        <Activity size={20} strokeWidth={2.5} color="#fff" />
      </div>
      <div>
        <div className="text-[15px] font-semibold tracking-tight">SessionScope</div>
        <div className="text-[11px] text-[var(--color-ink-3)]">Game performance</div>
      </div>
    </div>
  );
}

export default function Sidebar({ active, onSelect, liveCount, paused, update }) {
  return (
    <aside className="flex w-60 shrink-0 flex-col gap-6 border-r border-[var(--color-hairline)] bg-[var(--color-panel)]/80 px-3 py-5">
      <Logo />
      <nav className="flex flex-col gap-1">
        {NAV.map(({ id, label, icon: Icon, soon }) => {
          const selected = id === active;
          return (
            <button
              key={id}
              disabled={soon}
              onClick={() => onSelect(id)}
              className={`flex items-center gap-3 rounded-lg px-3 py-2 text-left text-sm transition-colors ${
                selected
                  ? "bg-[var(--color-raised)] text-[var(--color-ink)]"
                  : "text-[var(--color-ink-2)] hover:bg-[var(--color-raised)]/60 hover:text-[var(--color-ink)]"
              } disabled:cursor-default disabled:opacity-45 disabled:hover:bg-transparent`}
            >
              <Icon size={18} color={selected ? "var(--color-accent)" : "currentColor"} />
              <span className="flex-1">{label}</span>
              {soon && (
                <span className="rounded-full bg-[var(--color-raised)] px-2 py-0.5 text-[10px] text-[var(--color-ink-3)]">
                  soon
                </span>
              )}
            </button>
          );
        })}
      </nav>

      <div className="mt-auto flex flex-col gap-3 px-2">
        {update && (
          <button
            onClick={() => onSelect("settings")}
            className="flex items-center gap-2 rounded-lg bg-[var(--color-raised)] px-3 py-2 text-left text-xs font-medium hover:bg-[var(--color-axis)]"
          >
            <ArrowUpCircle size={15} color="var(--color-accent)" />
            Version {update.version} is ready
          </button>
        )}
        <div className="flex items-center gap-2 text-xs text-[var(--color-ink-2)]">
          <span
            className={`h-2 w-2 rounded-full ${liveCount && !paused ? "animate-pulse" : ""}`}
            style={{
              background: paused ? "var(--color-warning)" : liveCount ? "var(--color-good)" : "var(--color-ink-3)",
            }}
          />
          {paused
            ? "Tracking paused"
            : liveCount
              ? `Logging ${liveCount} game${liveCount > 1 ? "s" : ""}`
              : "Watching for games"}
        </div>
      </div>
    </aside>
  );
}
