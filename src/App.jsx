import { useEffect, useState } from "react";
import {
  Activity,
  CheckCircle2,
  Database,
  Gamepad2,
  History,
  LayoutDashboard,
  Settings,
  ShieldAlert,
  ShieldCheck,
  XCircle,
} from "lucide-react";

import { getAppStatus } from "./services/app";

const NAV = [
  { id: "home", label: "Home", icon: LayoutDashboard },
  { id: "games", label: "Games", icon: Gamepad2, soon: true },
  { id: "sessions", label: "Sessions", icon: History, soon: true },
  { id: "settings", label: "Settings", icon: Settings, soon: true },
];

// Preview of the metric colours every chart will use.
const METRICS = [
  { label: "FPS", color: "var(--metric-fps)" },
  { label: "Frame time", color: "var(--metric-frametime)" },
  { label: "GPU", color: "var(--metric-gpu)" },
  { label: "CPU", color: "var(--metric-cpu)" },
  { label: "Temperature", color: "var(--metric-temp)" },
  { label: "VRAM", color: "var(--metric-vram)" },
  { label: "Power", color: "var(--metric-power)" },
  { label: "RAM", color: "var(--metric-ram)" },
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

function Sidebar({ active, onSelect }) {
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
              className={`group flex items-center gap-3 rounded-lg px-3 py-2 text-left text-sm transition-colors ${
                selected
                  ? "bg-[var(--color-raised)] text-[var(--color-ink)]"
                  : "text-[var(--color-ink-2)] hover:bg-[var(--color-raised)]/60 hover:text-[var(--color-ink)]"
              } disabled:cursor-default disabled:opacity-45 disabled:hover:bg-transparent`}
            >
              <Icon
                size={18}
                color={selected ? "var(--color-accent)" : "currentColor"}
              />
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
    </aside>
  );
}

function StatusRow({ ok, warn, icon: Icon, title, detail }) {
  const state = ok ? "good" : warn ? "warning" : "critical";
  const StateIcon = ok ? CheckCircle2 : warn ? ShieldAlert : XCircle;
  const label = ok ? "Ready" : warn ? "Needed later" : "Problem";
  return (
    <div className="flex items-start gap-4 rounded-xl bg-[var(--color-raised)]/60 p-4">
      <div className="grid h-10 w-10 shrink-0 place-items-center rounded-lg bg-[var(--color-card)]">
        <Icon size={20} color="var(--color-ink-2)" />
      </div>
      <div className="min-w-0 flex-1">
        <div className="text-sm font-medium">{title}</div>
        <div className="mt-0.5 break-all text-xs text-[var(--color-ink-2)]">{detail}</div>
      </div>
      <div
        className="flex shrink-0 items-center gap-1.5 text-xs font-medium"
        style={{ color: `var(--color-${state})` }}
      >
        <StateIcon size={16} />
        <span className="text-[var(--color-ink)]">{label}</span>
      </div>
    </div>
  );
}

function Home({ status, error }) {
  return (
    <div className="mx-auto flex max-w-5xl flex-col gap-6">
      <header>
        <h1 className="text-2xl font-semibold tracking-tight">Welcome to SessionScope</h1>
        <p className="mt-1 text-sm text-[var(--color-ink-2)]">
          Games you launch will be detected and logged automatically. Tracking arrives in the next stages; this page shows that the foundations are in place.
        </p>
      </header>

      <section className="card p-5">
        <h2 className="mb-4 text-sm font-semibold uppercase tracking-wider text-[var(--color-ink-3)]">
          System check
        </h2>
        {error && <StatusRow ok={false} icon={XCircle} title="Could not reach the app core" detail={error} />}
        {!status && !error && <div className="text-sm text-[var(--color-ink-2)]">Checking…</div>}
        {status && (
          <div className="flex flex-col gap-3">
            <StatusRow
              ok={status.database.Ok !== undefined}
              icon={Database}
              title="Session database"
              detail={
                status.database.Ok
                  ? `${status.database.Ok.path} · schema v${status.database.Ok.schemaVersion}`
                  : status.database.Err
              }
            />
            <StatusRow
              ok={status.presentMon.verified}
              icon={Activity}
              title={`PresentMon ${status.presentMon.version}`}
              detail={status.presentMon.verified ? status.presentMon.path : status.presentMon.error}
            />
            <StatusRow
              ok={status.elevated}
              warn={!status.elevated}
              icon={status.elevated ? ShieldCheck : ShieldAlert}
              title="Administrator rights"
              detail={
                status.elevated
                  ? "Running elevated: frame capture will work."
                  : "Frame capture needs elevation. Stage 4 sets SessionScope to start elevated without a prompt."
              }
            />
          </div>
        )}
      </section>

      <section className="card p-5">
        <h2 className="mb-4 text-sm font-semibold uppercase tracking-wider text-[var(--color-ink-3)]">
          Metric colours
        </h2>
        <div className="grid grid-cols-4 gap-3">
          {METRICS.map(({ label, color }) => (
            <div key={label} className="flex items-center gap-3 rounded-lg bg-[var(--color-raised)]/60 px-3 py-2.5">
              <span className="h-3 w-8 rounded-full" style={{ background: color, boxShadow: `0 0 12px ${color}` }} />
              <span className="text-sm">{label}</span>
            </div>
          ))}
        </div>
      </section>

      {status && (
        <footer className="text-xs text-[var(--color-ink-3)]">
          SessionScope {status.version} · data in {status.dataDir}
        </footer>
      )}
    </div>
  );
}

export default function App() {
  const [page, setPage] = useState("home");
  const [status, setStatus] = useState(null);
  const [error, setError] = useState(null);

  useEffect(() => {
    getAppStatus().then(setStatus, (e) => setError(String(e)));
  }, []);

  return (
    <div className="app-backdrop flex h-full">
      <Sidebar active={page} onSelect={setPage} />
      <main className="flex-1 overflow-y-auto px-10 py-8">
        {page === "home" && <Home status={status} error={error} />}
      </main>
    </div>
  );
}
