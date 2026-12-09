import { useEffect, useState } from "react";
import { AlertTriangle, CheckCircle2, Database, Loader2, MonitorUp, Pause, Play, ShieldCheck } from "lucide-react";

import { formatWhen } from "../lib/format";
import { getDataInfo, joinPerfLogUsers, onEvent, setAutostart, setFetchArt, setPaused, setRetention, setTrayOptions } from "../services/app";
import OverlaySettings from "./OverlaySettings";

export function Toggle({ checked, onChange, disabled }) {
  return (
    <button
      role="switch"
      aria-checked={checked}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className="relative h-6 w-11 shrink-0 rounded-full transition-colors disabled:opacity-40"
      style={{ background: checked ? "var(--color-accent)" : "var(--color-axis)" }}
    >
      <span
        className="absolute top-0.5 h-5 w-5 rounded-full bg-white shadow transition-[left] duration-200"
        style={{ left: checked ? "1.375rem" : "0.125rem" }}
      />
    </button>
  );
}

export function Row({ title, detail, children }) {
  return (
    <div className="flex items-center gap-6 border-t border-[var(--color-hairline)] py-4 first:border-t-0 first:pt-0 last:pb-0">
      <div className="min-w-0 flex-1">
        <div className="text-sm font-medium">{title}</div>
        {detail && <div className="mt-0.5 text-xs text-[var(--color-ink-3)]">{detail}</div>}
      </div>
      {children}
    </div>
  );
}

function Section({ title, children }) {
  return (
    <section className="card p-6">
      <h2 className="mb-4 text-xs font-medium uppercase tracking-wider text-[var(--color-ink-2)]">{title}</h2>
      {children}
    </section>
  );
}

export function CaptureRights({ settings, onChanged, title = "Frame capture" }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(null);
  const rights = settings.captureRights;

  async function join() {
    setBusy(true);
    setError(null);
    try {
      onChanged(await joinPerfLogUsers());
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  if (rights !== "none") {
    return (
      <Row
        title={title}
        detail={
          rights === "elevated"
            ? "Running as administrator: PresentMon can record frames."
            : "Your account is in Performance Log Users: frames are recorded without administrator rights or prompts."
        }
      >
        <span className="flex items-center gap-1.5 text-xs font-medium" style={{ color: "var(--color-good)" }}>
          <CheckCircle2 size={15} /> Ready
        </span>
      </Row>
    );
  }
  return (
    <Row
      title={title}
      detail={
        settings.captureGroupPending
          ? "Added to Performance Log Users. Sign out of Windows and back in to finish."
          : "PresentMon needs administrator rights or membership in the Windows Performance Log Users group. Joining the group asks for permission once; after that SessionScope records frames without prompts."
      }
    >
      <div className="flex flex-col items-end gap-1">
        {settings.captureGroupPending ? (
          <span className="flex items-center gap-1.5 text-xs font-medium" style={{ color: "var(--color-warning)" }}>
            <AlertTriangle size={15} /> Sign-in needed
          </span>
        ) : (
          <button
            onClick={join}
            disabled={busy}
            className="flex items-center gap-2 rounded-lg bg-[var(--color-accent)] px-3 py-2 text-sm font-medium text-white hover:opacity-90 disabled:opacity-50"
          >
            {busy ? <Loader2 size={15} className="animate-spin" /> : <ShieldCheck size={15} />}
            Allow frame capture
          </button>
        )}
        {error && <span className="text-xs" style={{ color: "var(--color-critical)" }}>{error}</span>}
      </div>
    </Row>
  );
}

const KEEP_OPTIONS = [
  [null, "Forever"],
  [730, "2 years"],
  [365, "1 year"],
  [180, "6 months"],
  [90, "3 months"],
  [30, "1 month"],
];

function KeepSelect({ value, onChange, max }) {
  return (
    <select
      value={value ?? ""}
      onChange={(e) => onChange(e.target.value === "" ? null : Number(e.target.value))}
      className="w-32 rounded-lg bg-[var(--color-raised)] px-3 py-2 text-sm outline-none"
    >
      {KEEP_OPTIONS.filter(([d]) => max == null || (d != null && d <= max)).map(([d, label]) => (
        <option key={label} value={d ?? ""}>
          {label}
        </option>
      ))}
    </select>
  );
}

function formatBytes(n) {
  if (n >= 1024 ** 3) return `${(n / 1024 ** 3).toFixed(1)} GB`;
  if (n >= 1024 ** 2) return `${(n / 1024 ** 2).toFixed(1)} MB`;
  return `${Math.max(1, Math.round(n / 1024))} KB`;
}

function DataSection({ settings, run }) {
  const [info, setInfo] = useState(null);
  useEffect(() => {
    const load = () => getDataInfo().then(setInfo, console.error);
    load();
    return onEvent("sessions-changed", load);
  }, []);
  const keepS = settings.keepSessionsDays ?? null;
  const keepT = settings.keepTimelinesDays ?? null;
  // Timelines never outlive their session.
  const save = (s, t) => run(setRetention(s, s != null && (t == null || t > s) ? s : t));

  return (
    <Section title="Data">
      <Row
        title="Database"
        detail={
          info
            ? `${info.sessions.toLocaleString()} session${info.sessions === 1 ? "" : "s"}${
                info.oldestSession ? ` since ${formatWhen(info.oldestSession)}` : ""
              } · stored on this PC only`
            : "…"
        }
      >
        <span className="flex items-center gap-2 text-sm tabular text-[var(--color-ink-2)]">
          <Database size={15} color="var(--color-accent)" />
          {info ? formatBytes(info.databaseBytes) : ""}
        </span>
      </Row>
      <Row
        title="Keep sessions"
        detail="Older sessions are deleted, stats and all. Runs at start and every few hours."
      >
        <KeepSelect value={keepS} onChange={(d) => save(d, keepT)} />
      </Row>
      <Row
        title="Keep detailed timelines"
        detail="The per-second charts take most of the space. Past this age only a session's summary is kept, so game trends still work."
      >
        <KeepSelect value={keepS != null && (keepT == null || keepT > keepS) ? keepS : keepT} max={keepS} onChange={(d) => save(keepS, d)} />
      </Row>
    </Section>
  );
}

export default function Settings({ settings, status, onChanged, overlay, onOverlayChanged }) {
  const [error, setError] = useState(null);
  if (!settings) return null;

  const run = (promise) =>
    promise.then(
      (next) => {
        setError(null);
        onChanged(next);
      },
      (e) => setError(String(e)),
    );

  const auto = settings.autostart;
  return (
    <div className="mx-auto max-w-3xl space-y-6">
      <header>
        <h1 className="text-3xl font-semibold tracking-tight">Settings</h1>
        <p className="mt-1 text-sm text-[var(--color-ink-2)]">How SessionScope records, shows its overlay, starts and hides.</p>
      </header>

      {error && (
        <div className="flex items-center gap-2 rounded-xl bg-[var(--color-raised)] px-4 py-3 text-sm">
          <AlertTriangle size={16} color="var(--color-critical)" /> {error}
        </div>
      )}

      <Section title="Tracking">
        <Row
          title={settings.paused ? "Tracking is paused" : "Tracking is on"}
          detail={
            settings.paused
              ? "No games are detected or logged until you resume. Also in the tray menu."
              : "Games are detected and logged automatically. Pausing ends any running session."
          }
        >
          <button
            onClick={() => run(setPaused(!settings.paused))}
            className="flex items-center gap-2 rounded-lg bg-[var(--color-raised)] px-3 py-2 text-sm hover:bg-[var(--color-axis)]"
          >
            {settings.paused ? <Play size={15} /> : <Pause size={15} />}
            {settings.paused ? "Resume" : "Pause"}
          </button>
        </Row>
        <CaptureRights settings={settings} onChanged={onChanged} />
      </Section>

      <OverlaySettings view={overlay} onChanged={onOverlayChanged} />

      <Section title="Startup">
        <Row title="Start with Windows" detail="Runs when you sign in, for your account only (no administrator rights).">
          <Toggle checked={auto.enabled} onChange={(on) => run(setAutostart(on, auto.minimized))} />
        </Row>
        <Row title="Start in the tray" detail="When started by Windows, stay in the tray instead of opening the window.">
          <Toggle
            checked={auto.minimized}
            disabled={!auto.enabled}
            onChange={(min) => run(setAutostart(true, min))}
          />
        </Row>
        {auto.enabled && auto.otherExe && (
          <div className="mt-3 flex items-center gap-2 text-xs text-[var(--color-ink-2)]">
            <MonitorUp size={14} color="var(--color-warning)" />
            Windows starts another copy of SessionScope. Turn this off and on to use this one.
          </div>
        )}
      </Section>

      <Section title="Library">
        <Row
          title="Download missing cover art"
          detail="Covers come from Steam's own cache first. For the rest, SessionScope asks Steam's store by game name, once per game, and keeps the images locally."
        >
          <Toggle checked={settings.fetchArt} onChange={(on) => run(setFetchArt(on))} />
        </Row>
      </Section>

      <DataSection settings={settings} run={run} />

      <Section title="Window">
        <Row
          title="Close button keeps SessionScope in the tray"
          detail="Closing the window keeps tracking in the background. Quit from the tray menu."
        >
          <Toggle
            checked={settings.closeToTray}
            onChange={(on) => run(setTrayOptions(on, settings.minimizeToTray))}
          />
        </Row>
        <Row title="Minimize to the tray" detail="Minimizing hides the window and frees its memory while you play.">
          <Toggle
            checked={settings.minimizeToTray}
            onChange={(on) => run(setTrayOptions(settings.closeToTray, on))}
          />
        </Row>
      </Section>

      {status && (
        <Section title="About">
          <Row title="Version" detail={`SessionScope ${status.version}`} />
          <Row title="Data folder" detail={status.dataDir} />
          <Row title="Log" detail={status.logPath} />
          <Row
            title="PresentMon"
            detail={`${status.presentMon.version}${status.presentMon.verified ? " · signature checked" : ""}`}
          />
        </Section>
      )}
    </div>
  );
}
