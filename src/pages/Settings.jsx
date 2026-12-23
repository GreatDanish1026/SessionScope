import { createContext, useContext, useId, useEffect, useState } from "react";
import { AlertTriangle, ArrowUpCircle, Sparkles, BellRing, CheckCircle2, Database, ExternalLink, FileText, FolderOpen, Code, Loader2, MonitorUp, Pause, Play, ShieldCheck, Thermometer } from "lucide-react";

import { formatWhen } from "../lib/format";
import {
  getCpuTempStatus,
  getReleaseNotes,
  getGpuSources,
  getDataInfo,
  joinPerfLogUsers,
  onEvent,
  openTarget,
  setAutostart,
  setFetchArt,
  setNotifySessionEnd,
  setPaused,
  setRetention,
  setTrayOptions,
  removeCpuTemp,
  setupCpuTemp,
  testNotification,
} from "../services/app";
import OverlaySettings from "./OverlaySettings";
import WhatsNew from "../components/WhatsNew";
import { installUpdate } from "../services/updates";
import { isLinux } from "../lib/platform";

/** The row a control sits in: its title names the control for screen readers. */
const RowLabel = createContext(null);

export function Toggle({ checked, onChange, disabled, label }) {
  const row = useContext(RowLabel);
  return (
    <button
      role="switch"
      aria-checked={checked}
      aria-label={label}
      aria-labelledby={label ? undefined : row ?? undefined}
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
  const id = useId();
  return (
    <div
      role="group"
      aria-labelledby={id}
      className="flex items-center gap-6 border-t border-[var(--color-hairline)] py-4 first:border-t-0 first:pt-0 last:pb-0"
    >
      <div className="min-w-0 flex-1">
        <div id={id} className="text-sm font-medium">
          {title}
        </div>
        {detail && <div className="mt-0.5 text-xs text-[var(--color-ink-3)]">{detail}</div>}
      </div>
      <RowLabel.Provider value={id}>{children}</RowLabel.Provider>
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
          rights === "vulkan-layer"
            ? "SessionScope's Vulkan layer records frames in games started with SESSIONSCOPE_LAYER=1 %command% in their Steam launch options."
            : rights === "elevated"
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

const HELPER_PROBLEMS = {
  "pawnio-missing": "The PawnIO driver is missing. Install it from pawnio.eu, then restart SessionScope.",
  "module-missing": "The helper's PawnIO module is missing. Set it up again.",
  unsupported: "This CPU is not supported yet.",
  "driver-error": "PawnIO refused the request. Your account may not be an administrator.",
};

const SOURCE_DETAIL = {
  NVML: "every reading",
  Windows: "load, VRAM, temperature",
  Kernel: "load, clock, temperature, memory, power",
};

function GpuSources() {
  const [gpus, setGpus] = useState(null);
  useEffect(() => {
    getGpuSources().then(setGpus, console.error);
  }, []);
  if (!gpus) return null;
  return (
    <Row
      title="GPU readings"
      detail={
        gpus.length
          ? isLinux
            ? "Readings follow the GPU the game draws on. NVIDIA cards are read through the NVIDIA driver; AMD and Intel GPUs through the kernel's driver, which has no memory use for Intel and no GPU power for an AMD processor's graphics."
            : "Readings follow the GPU the game draws on. NVIDIA cards are read through the NVIDIA driver; others through Windows, which has no clock speed or power draw."
          : "No GPU found: GPU readings are off."
      }
    >
      <div className="flex max-w-[60%] flex-col items-end gap-1 text-right">
        {gpus.map((g, i) => (
          <div key={i} className="text-sm">
            <span className="font-medium">{g.name}</span>
            <span className="ml-2 text-xs text-[var(--color-ink-3)]">
              {g.source === "NVML" ? "NVIDIA driver" : g.source === "Kernel" ? "Kernel driver" : "Windows"} ·{" "}
              {SOURCE_DETAIL[g.source]}
            </span>
          </div>
        ))}
      </div>
    </Row>
  );
}

export function CpuTemperature() {
  const [status, setStatus] = useState(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(null);

  useEffect(() => {
    const load = () => getCpuTempStatus().then(setStatus, console.error);
    load();
    const timer = setInterval(load, 2000);
    return () => clearInterval(timer);
  }, []);

  async function act(fn) {
    setBusy(true);
    setError(null);
    try {
      await fn();
      setStatus(await getCpuTempStatus());
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  if (!status) return null;
  const problem = status.setUp && HELPER_PROBLEMS[status.helper];
  let detail;
  if (status.cpu === "other") detail = "Not available for this CPU.";
  else if (!status.pawnioInstalled)
    detail = "Needs the free PawnIO driver (pawnio.eu), which hardware monitors such as FanControl and LibreHardwareMonitor also use. Install it, then set up here.";
  else if (!status.setUp)
    detail =
      "Reading the CPU sensor needs administrator rights. Setting up asks Windows once, then a small helper starts with SessionScope without prompts.";
  else if (problem) detail = problem;
  else if (status.outdated) detail = "SessionScope was updated: set up again to update the helper (one prompt).";
  else if (status.helper === "ok")
    detail = isLinux
      ? "Read from the kernel's CPU sensor (hwmon), no setup needed. Recorded every second with each session and shown on the overlay."
      : "Recorded every second with each session and shown on the overlay.";
  else detail = "Starting the helper…";

  const button = (label, fn, primary) => (
    <button
      onClick={() => act(fn)}
      disabled={busy}
      className={
        primary
          ? "flex items-center gap-2 rounded-lg bg-[var(--color-accent)] px-3 py-2 text-sm font-medium text-white hover:opacity-90 disabled:opacity-50"
          : "rounded-lg px-2.5 py-1.5 text-xs text-[var(--color-ink-2)] hover:bg-[var(--color-raised)] hover:text-[var(--color-ink)] disabled:opacity-50"
      }
    >
      {primary && (busy ? <Loader2 size={15} className="animate-spin" /> : <ShieldCheck size={15} />)}
      {label}
    </button>
  );

  return (
    <Row title="CPU temperature" detail={detail}>
      <div className="flex flex-col items-end gap-1">
        {status.cpu !== "other" && status.pawnioInstalled && (
          <div className="flex items-center gap-3">
            {status.setUp && status.helper === "ok" && status.tempC != null && (
              <span className="flex items-center gap-1.5 text-sm tabular font-medium">
                <Thermometer size={15} color="var(--metric-cpu)" />
                {Math.round(status.tempC)} °C
              </span>
            )}
            {status.needsSetup && status.setUp && button("Remove", removeCpuTemp, false)}
            {status.needsSetup && (!status.setUp || status.outdated || status.helper === "module-missing") &&
              button(status.setUp ? "Set up again" : "Set up", setupCpuTemp, true)}
          </div>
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
  const row = useContext(RowLabel);
  return (
    <select
      aria-labelledby={row ?? undefined}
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

/// About how fast the database grows, from what it holds (most of it is the
/// per-second timelines). Shown once there is an hour of play to go on.
function growth(info) {
  if (!(info.timelineHours >= 1)) return "";
  const perHour = info.databaseBytes / info.timelineHours;
  return ` · about ${formatBytes(perHour)} per hour played, ${formatBytes(perHour * 500)} for 500 hours`;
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
              } · stored on this PC only${growth(info)}`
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

function LinkButton({ icon: Icon, label, target, onError }) {
  return (
    <button
      onClick={() => openTarget(target).catch((e) => onError(String(e)))}
      className="flex items-center gap-2 rounded-lg bg-[var(--color-raised)] px-3 py-2 text-sm hover:bg-[var(--color-axis)]"
    >
      <Icon size={15} color="var(--color-accent)" /> {label}
    </button>
  );
}

const CREDITS = isLinux
  ? [
      ["Tauri", "Tauri Programme", "MIT / Apache-2.0", "app shell"],
      ["SQLite", "SQLite authors", "public domain", "session database"],
      ["uPlot", "Leon Sorokin", "MIT", "charts"],
      ["React", "Meta", "MIT", "interface"],
      ["Lucide", "Lucide contributors", "ISC", "icons"],
      ["Dear ImGui", "Omar Cornut", "MIT", "in-game overlay"],
      ["Inter", "Rasmus Andersson", "SIL OFL 1.1", "in-game overlay font"],
      ["ashpd", "Bilal Elmoussaoui", "MIT", "desktop shortcut"],
    ]
  : [
      ["PresentMon", "Intel", "MIT", "frame timing"],
      ["Tauri", "Tauri Programme", "MIT / Apache-2.0", "app shell"],
      ["SQLite", "SQLite authors", "public domain", "session database"],
      ["uPlot", "Leon Sorokin", "MIT", "charts"],
      ["React", "Meta", "MIT", "interface"],
      ["Lucide", "Lucide contributors", "ISC", "icons"],
      ["PawnIO modules", "namazso", "LGPL-2.1", "CPU temperature"],
      ["DXVK 3.2.1", "Philip Rebohle and contributors", "zlib", "DirectX 9 and 11 on Vulkan"],
      ["Dear ImGui", "Omar Cornut", "MIT", "in-game overlay"],
      ["MinHook", "Tsuda Kageyu", "BSD-2-Clause", "in-game overlay"],
    ];

/** The bold titles of changelog bullets ("- **Title:** text"), else the text. */
/// The bold titles of a release's bullets ("- **Title:** text"); without
/// any, the first sentence of plain text, markdown stripped.
function headlines(body) {
  const titles = [...body.matchAll(/^\s*- \*\*([^*]+?):?\*\*/gm)].map((m) => m[1].trim());
  if (titles.length) return titles;
  const plain = body.replace(/[*#`_]/g, "").replace(/^\s*- /gm, "").replace(/\s+/g, " ").trim();
  const first = plain.match(/^.{1,160}?[.!?](\s|$)/)?.[0] ?? plain.slice(0, 160);
  return first ? [first.trim() + (first.length < plain.length && !/[.!?]\s*$/.test(first) ? "…" : "")] : [];
}

const SHOWN_HEADLINES = 5;

/// What an available update brings: its headlines as a short list and the
/// full notes one click away.
function UpdateNotes({ update, onOpen }) {
  const items = headlines(update.body);
  const shown = items.slice(0, SHOWN_HEADLINES);
  const more = items.length - shown.length;
  return (
    <div className="mt-2">
      <ul className="flex flex-col gap-1">
        {shown.map((t) => (
          <li key={t} className="flex items-baseline gap-2 text-xs text-[var(--color-ink-2)]">
            <span className="h-1.5 w-1.5 shrink-0 translate-y-[-1px] rounded-full bg-[var(--color-accent)]" />
            <span className="min-w-0">{t}</span>
          </li>
        ))}
      </ul>
      <button onClick={onOpen} className="mt-1.5 text-xs font-medium text-[var(--color-accent)] hover:underline">
        {more > 0 ? `${more} more · read all notes` : "Read the full notes"}
      </button>
    </div>
  );
}

function Updates({ updates, liveCount }) {
  const { update, checking, lastError, checkedAt, failed, checkNow } = updates;
  const [progress, setProgress] = useState(null);
  const [error, setError] = useState(null);
  const [notesOpen, setNotesOpen] = useState(false);
  const installing = progress != null;

  async function install() {
    setError(null);
    setProgress(0);
    try {
      await installUpdate(update, setProgress);
    } catch (e) {
      setError(String(e));
      setProgress(null);
    }
  }

  let detail;
  if (installing) detail = progress < 1 ? `Downloading… ${Math.round(progress * 100)}%` : "Installing; SessionScope restarts by itself.";
  else if (update)
    detail = liveCount
      ? `Version ${update.version} is ready. Finish your game first: updating closes SessionScope and ends the session.`
      : `Version ${update.version} is ready. SessionScope closes, updates and starts again; your data stays.`;
  else if (lastError) detail = `Could not check: ${lastError}`;
  else if (checkedAt && !failed) detail = `Up to date · checked ${formatWhen(checkedAt)}`;
  else if (failed) detail = "The last automatic check could not reach GitHub.";
  else detail = "Checked automatically while SessionScope runs.";

  return (
    <div className="flex items-center gap-6 border-b border-[var(--color-hairline)] px-6 py-4">
      <div className="min-w-0 flex-1">
        <div className="text-sm font-medium">Updates</div>
        <div className="mt-0.5 text-xs text-[var(--color-ink-3)]">{detail}</div>
        {error && (
          <div className="mt-1 text-xs" style={{ color: "var(--color-critical)" }}>
            {error}
          </div>
        )}
        {!error && update?.body && !installing && <UpdateNotes update={update} onOpen={() => setNotesOpen(true)} />}
        {notesOpen && update?.body && (
          <WhatsNew
            whatsNew={{ version: update.version, notes: update.body }}
            subtitle="Ready to install from here. Your sessions and settings are kept."
            onClose={() => setNotesOpen(false)}
          />
        )}
      </div>
      {update ? (
        <button
          onClick={install}
          disabled={installing || liveCount > 0}
          className="flex items-center gap-2 rounded-lg bg-[var(--color-accent)] px-3 py-2 text-sm font-medium text-white hover:opacity-90 disabled:opacity-50"
        >
          {installing ? <Loader2 size={15} className="animate-spin" /> : <ArrowUpCircle size={15} />}
          Update to {update.version}
        </button>
      ) : (
        <button
          onClick={() => checkNow(false)}
          disabled={checking}
          className="flex items-center gap-2 rounded-lg bg-[var(--color-raised)] px-3 py-2 text-sm hover:bg-[var(--color-axis)] disabled:opacity-50"
        >
          {checking && <Loader2 size={15} className="animate-spin" />}
          Check for updates
        </button>
      )}
    </div>
  );
}

function About({ status, onError, updates, liveCount }) {
  const [notes, setNotes] = useState(null);
  const showNotes = () => getReleaseNotes().then((n) => (n ? setNotes(n) : onError("No notes for this version.")), (e) => onError(String(e)));
  return (
    <section className="card overflow-hidden">
      <div className="flex items-center gap-5 border-b border-[var(--color-hairline)] p-6">
        <div className="grid h-14 w-14 shrink-0 place-items-center rounded-2xl bg-gradient-to-br from-[#3b9cff] to-[#9a80fb] shadow-lg">
          <svg viewBox="0 0 24 24" width="28" height="28" fill="none" stroke="white" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
            <path d="M3 12h4l3-8 4 16 3-8h4" />
          </svg>
        </div>
        <div className="min-w-0 flex-1">
          <div className="text-lg font-semibold">SessionScope</div>
          <div className="text-sm text-[var(--color-ink-2)]">
            Version {status.version} · by GreatDanish · MIT licence · free and open source
          </div>
        </div>
        <LinkButton icon={Code} label="GitHub" target="repo" onError={onError} />
      </div>
      <Updates updates={updates} liveCount={liveCount} />
      <div className="p-6">
        <div className="flex flex-wrap gap-2">
          <button
            onClick={showNotes}
            className="flex items-center gap-2 rounded-lg bg-[var(--color-raised)] px-3 py-2 text-sm hover:bg-[var(--color-axis)]"
          >
            <Sparkles size={15} color="var(--color-accent)" /> What's new
          </button>
          <LinkButton icon={FolderOpen} label="Open data folder" target="data" onError={onError} />
          <LinkButton icon={FileText} label="Show log file" target="log" onError={onError} />
          <LinkButton icon={ExternalLink} label="Releases" target="releases" onError={onError} />
          <LinkButton icon={ExternalLink} label="Report a problem" target="issues" onError={onError} />
        </div>
        <div className="mt-5 grid gap-x-8 gap-y-1 text-xs text-[var(--color-ink-3)] sm:grid-cols-2">
          <div>
            Data folder <span className="text-[var(--color-ink-2)]">{status.dataDir}</span>
          </div>
          <div>
            PresentMon{" "}
            <span className="text-[var(--color-ink-2)]">
              {status.presentMon.version}
              {status.presentMon.verified ? " · signature checked" : ""}
            </span>
          </div>
        </div>
        <h3 className="mb-2 mt-6 text-xs font-medium uppercase tracking-wider text-[var(--color-ink-2)]">Built with</h3>
        <div className="grid gap-x-8 gap-y-1.5 text-sm sm:grid-cols-2">
          {CREDITS.map(([name, by, licence, role]) => (
            <div key={name} className="flex items-baseline justify-between gap-3">
              <span>
                {name} <span className="text-xs text-[var(--color-ink-3)]">· {role}</span>
              </span>
              <span className="text-xs text-[var(--color-ink-3)]">
                {by}, {licence}
              </span>
            </div>
          ))}
        </div>
        <p className="mt-5 text-xs text-[var(--color-ink-3)]">
          Everything SessionScope records stays on this PC. The only network requests are the update check (GitHub
          releases) and cover art from Steam's store (game names only, only while that setting is on).
        </p>
      </div>
      {notes && <WhatsNew whatsNew={notes} afterUpdate={false} onClose={() => setNotes(null)} />}
    </section>
  );
}

export default function Settings({ settings, status, onChanged, overlay, onOverlayChanged, updates, liveCount }) {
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
        <GpuSources />
        <CpuTemperature />
        <Row
          title="Notify when a session ends"
          detail={`A ${isLinux ? "desktop" : "Windows"} notification with the average FPS, 1% low and stutters after each session of a minute or more.`}
        >
          <div className="flex items-center gap-3">
            <button
              onClick={() => testNotification().catch((e) => setError(String(e)))}
              className="flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs text-[var(--color-ink-2)] hover:bg-[var(--color-raised)] hover:text-[var(--color-ink)]"
            >
              <BellRing size={13} /> Show an example
            </button>
            <Toggle checked={settings.notifySessionEnd} onChange={(on) => run(setNotifySessionEnd(on))} />
          </div>
        </Row>
      </Section>

      <OverlaySettings view={overlay} onChanged={onOverlayChanged} />

      <Section title="Startup">
        <Row
          title={isLinux ? "Start at login" : "Start with Windows"}
          detail={
            isLinux
              ? "Runs when you log in to the desktop, for your account only (a file in ~/.config/autostart)."
              : "Runs when you sign in, for your account only (no administrator rights)."
          }
        >
          <Toggle checked={auto.enabled} onChange={(on) => run(setAutostart(on, auto.minimized))} />
        </Row>
        <Row
          title="Start in the tray"
          detail={`When started ${isLinux ? "at login" : "by Windows"}, stay in the tray instead of opening the window.`}
        >
          <Toggle
            checked={auto.minimized}
            disabled={!auto.enabled}
            onChange={(min) => run(setAutostart(true, min))}
          />
        </Row>
        {auto.enabled && auto.otherExe && (
          <div className="mt-3 flex items-center gap-2 text-xs text-[var(--color-ink-2)]">
            <MonitorUp size={14} color="var(--color-warning)" />
            {isLinux ? "Login starts" : "Windows starts"} another copy of SessionScope. Turn this off and on to use this one.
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

      {status && <About status={status} onError={setError} updates={updates} liveCount={liveCount} />}
    </div>
  );
}
