import { createContext, useContext, useId, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Keyboard } from "lucide-react";

import OverlayPanel, { sampleData } from "../overlay/OverlayPanel";
import { isLinux } from "../lib/platform";
import { configureOverlayHotkey, setOverlaySettings } from "../services/app";

/** The row a control sits in: its title names the control for screen readers. */
const RowLabel = createContext(null);

export function Toggle({ checked, onChange, label, labelledBy, disabled = false }) {
  const row = useContext(RowLabel);
  return (
    <button
      role="switch"
      aria-checked={checked}
      aria-label={label}
      aria-labelledby={label ? undefined : (labelledBy ?? row ?? undefined)}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className="relative h-6 w-11 shrink-0 rounded-full transition-colors disabled:cursor-not-allowed disabled:opacity-40"
      style={{ background: checked ? "var(--color-accent)" : "var(--color-axis)" }}
    >
      <span
        className="absolute top-0.5 h-5 w-5 rounded-full bg-white shadow transition-[left] duration-200"
        style={{ left: checked ? "1.375rem" : "0.125rem" }}
      />
    </button>
  );
}

function Segmented({ value, options, onChange }) {
  return (
    <div className="flex rounded-lg bg-[var(--color-raised)] p-0.5">
      {options.map(([id, label]) => (
        <button
          key={id}
          onClick={() => onChange(id)}
          className={`rounded-md px-3 py-1.5 text-xs font-medium transition-colors ${
            value === id ? "bg-[var(--color-axis)] text-[var(--color-ink)]" : "text-[var(--color-ink-2)] hover:text-[var(--color-ink)]"
          }`}
        >
          {label}
        </button>
      ))}
    </div>
  );
}

function CornerPicker({ value, onChange }) {
  const corners = ["top-left", "top-center", "top-right", "bottom-left", "bottom-center", "bottom-right"];
  return (
    <div className="grid h-14 w-32 grid-cols-3 gap-1 rounded-lg bg-[var(--color-raised)] p-1">
      {corners.map((c) => (
        <button
          key={c}
          title={c.replace("-", " ")}
          onClick={() => onChange(c)}
          className={`flex rounded ${c.startsWith("top") ? "items-start" : "items-end"} ${
            c.endsWith("left") ? "justify-start" : c.endsWith("center") ? "justify-center" : "justify-end"
          } p-1 ${value === c ? "bg-[var(--color-axis)]" : "hover:bg-[var(--color-axis)]/50"}`}
        >
          <span
            className="h-2 w-3 rounded-sm"
            style={{ background: value === c ? "var(--color-accent)" : "var(--color-ink-3)" }}
          />
        </button>
      ))}
    </div>
  );
}

/** Turns a keydown into the global-shortcut syntax, e.g. "Ctrl+Shift+F10". */
function shortcutFrom(e) {
  const code = e.code;
  if (["ControlLeft", "ControlRight", "ShiftLeft", "ShiftRight", "AltLeft", "AltRight", "MetaLeft", "MetaRight"].includes(code))
    return null;
  let key = code;
  if (code.startsWith("Key")) key = code.slice(3);
  else if (code.startsWith("Digit")) key = code.slice(5);
  const mods = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Super"].filter(Boolean);
  const isFKey = /^F\d{1,2}$/.test(key);
  if (!mods.length && !isFKey) return { error: "Use at least one of Ctrl, Alt or Shift (or an F key)." };
  return { value: [...mods, key].join("+") };
}

// Linux: the desktop binds the hotkey (shortcut portal) and keeps the trigger it bound, so it is
// shown here and changed in the desktop's shortcut settings.
export function DesktopHotkey({ bound, onError }) {
  return (
    <div className="flex flex-col items-end gap-1">
      <div className="flex items-center gap-2">
        <span className="flex min-w-28 items-center justify-center gap-2 rounded-lg bg-[var(--color-raised)] px-3 py-2 text-sm font-medium text-[var(--color-ink)]">
          <Keyboard size={15} />
          {bound ?? "Not bound yet"}
        </span>
        <button
          onClick={() => configureOverlayHotkey().catch((e) => onError(String(e)))}
          className="rounded-lg bg-[var(--color-raised)] px-3 py-2 text-sm font-medium text-[var(--color-ink)] hover:bg-[var(--color-axis)]"
        >
          Change in System Settings
        </button>
      </div>
    </div>
  );
}

export function HotkeyField({ value, onChange }) {
  const [recording, setRecording] = useState(false);
  const [hint, setHint] = useState(null);

  useEffect(() => {
    if (!recording) return;
    const onKey = (e) => {
      e.preventDefault();
      if (e.code === "Escape") {
        setRecording(false);
        return;
      }
      const result = shortcutFrom(e);
      if (!result) return;
      if (result.error) {
        setHint(result.error);
        return;
      }
      setRecording(false);
      setHint(null);
      onChange(result.value);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [recording, onChange]);

  return (
    <div className="flex flex-col items-end gap-1">
      <button
        onClick={() => {
          setRecording(!recording);
          setHint(null);
        }}
        className={`flex min-w-40 items-center justify-center gap-2 rounded-lg px-3 py-2 text-sm font-medium ${
          recording
            ? "bg-[var(--color-accent)] text-white"
            : "bg-[var(--color-raised)] text-[var(--color-ink)] hover:bg-[var(--color-axis)]"
        }`}
      >
        <Keyboard size={15} />
        {recording ? "Press keys… (Esc cancels)" : value}
      </button>
      {hint && <span className="text-xs" style={{ color: "var(--color-warning)" }}>{hint}</span>}
    </div>
  );
}

function Row({ title, detail, children }) {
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

const METRICS = [
  ["showGraph", "Frame-time graph"],
  ["showLows", "1% low"],
  ["showGpu", "GPU"],
  ["showCpu", "CPU"],
  ["showMemory", "Memory"],
];

/** Preview: the overlay over a stand-in game scene, in the chosen corner. */
function Preview({ settings }) {
  const pos = {
    "top-left": ["left-4 top-4", "top left"],
    "top-center": ["left-1/2 top-4", "top center"],
    "top-right": ["right-4 top-4", "top right"],
    "bottom-left": ["left-4 bottom-4", "bottom left"],
    "bottom-center": ["left-1/2 bottom-4", "bottom center"],
    "bottom-right": ["right-4 bottom-4", "bottom right"],
  }[settings.corner] ?? ["left-4 top-4", "top left"];
  // The preview box is narrower than a screen: shrink the overlay to fit it.
  const box = useRef(null);
  const panel = useRef(null);
  const [scale, setScale] = useState(1);
  useLayoutEffect(() => {
    const fit = () => {
      if (!box.current || !panel.current) return;
      const room = box.current.clientWidth - 32;
      const width = panel.current.scrollWidth;
      setScale(width > room ? room / width : 1);
    };
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(box.current);
    observer.observe(panel.current);
    return () => observer.disconnect();
  }, []);
  const centered = settings.corner.endsWith("center");
  return (
    <div
      ref={box}
      className="relative h-72 overflow-hidden rounded-xl"
      style={{
        background:
          "radial-gradient(40rem 18rem at 70% 110%, #c9773a 0%, transparent 60%), radial-gradient(30rem 14rem at 20% 0%, #4f7fa8 0%, transparent 70%), linear-gradient(180deg, #2b3a4d 0%, #7a6d5c 55%, #2a2420 100%)",
      }}
    >
      <div className="absolute inset-x-0 bottom-0 h-24 bg-gradient-to-t from-black/50 to-transparent" />
      <div
        className={`absolute ${pos[0]}`}
        style={{
          transform: `${centered ? "translateX(-50%) " : ""}scale(${scale})`,
          transformOrigin: pos[1],
        }}
      >
        <div ref={panel} className="w-max">
          <OverlayPanel data={sampleData(settings)} />
        </div>
      </div>
      <div className="absolute bottom-2 right-3 text-[10px] uppercase tracking-wider text-white/50">Preview</div>
    </div>
  );
}

export default function OverlaySettings({ view, onChanged }) {
  const [error, setError] = useState(null);
  if (!view) return null;
  const s = view.settings;

  const save = (patch) =>
    setOverlaySettings({ ...s, ...patch }).then(
      (next) => {
        setError(null);
        onChanged(next);
      },
      (e) => setError(String(e)),
    );

  return (
    <section className="card p-6">
      <h2 className="mb-4 text-xs font-medium uppercase tracking-wider text-[var(--color-ink-2)]">In-game overlay</h2>

      <Preview settings={s} />
      {error && (
        <div className="mt-3 text-xs" style={{ color: "var(--color-critical)" }}>
          {error}
        </div>
      )}

      <div className="mt-5">
        <Row
          title="Show the overlay while a game is logged"
          detail={
            isLinux
              ? "Drawn inside the game by SessionScope's Vulkan layer, in games started with SESSIONSCOPE_LAYER=1 %command% in their Steam launch options. No other software needed."
              : "Drawn in its own see-through window: no other software needed. Works in borderless and windowed games."
          }
        >
          <Toggle checked={s.enabled} onChange={(enabled) => save({ enabled })} />
        </Row>
        {view.hotkeyDesktop ? (
          <Row
            title="Hotkey"
            detail="Turns the overlay on and off from inside a game. The desktop holds the shortcut: change it in its shortcut settings."
          >
            <DesktopHotkey bound={view.hotkeyBound} onError={setError} />
          </Row>
        ) : (
          <Row title="Hotkey" detail="Turns the overlay on and off from inside a game.">
            <HotkeyField value={s.hotkey} onChange={(hotkey) => save({ hotkey })} />
          </Row>
        )}
        <Row
          title="Layout"
          detail={s.corner.endsWith("center") ? "Centered positions always show one line." : undefined}
        >
          <Segmented
            value={s.corner.endsWith("center") ? "compact" : s.layout}
            options={[
              ["full", "Full"],
              ["compact", "Compact"],
            ]}
            onChange={(layout) => save({ layout })}
          />
        </Row>
        <Row title="Size">
          <Segmented
            value={s.size}
            options={[
              ["small", "Small"],
              ["medium", "Medium"],
              ["large", "Large"],
            ]}
            onChange={(size) => save({ size })}
          />
        </Row>
        <Row title="Position" detail="Corners or centered along the top or bottom edge.">
          <CornerPicker value={s.corner} onChange={(corner) => save({ corner })} />
        </Row>
        <Row title="Backdrop" detail="0% keeps the overlay fully transparent; raise it for a dark panel behind the numbers.">
          <div className="flex items-center gap-3">
            <input
              aria-label="Backdrop opacity"
              type="range"
              min="0"
              max="100"
              step="5"
              value={Math.round(s.opacity * 100)}
              onChange={(e) => save({ opacity: Number(e.target.value) / 100 })}
              className="w-36 accent-[var(--color-accent)]"
            />
            <span className="tabular w-10 text-right text-sm">{Math.round(s.opacity * 100)}%</span>
          </div>
        </Row>
        <Row title="Show">
          <div className="flex flex-wrap justify-end gap-2">
            {METRICS.map(([key, label]) => (
              <button
                key={key}
                onClick={() => save({ [key]: !s[key] })}
                className={`rounded-full border px-3 py-1 text-xs transition-colors ${
                  s[key]
                    ? "border-[var(--color-accent)] bg-[var(--color-accent)]/15 text-[var(--color-ink)]"
                    : "border-[var(--color-hairline)] text-[var(--color-ink-3)] hover:text-[var(--color-ink)]"
                }`}
              >
                {label}
              </button>
            ))}
          </div>
        </Row>
        {!isLinux && (
        <Row
          title="Inside games"
          detail={
            view.inGameNames?.length
              ? `Drawn inside ${view.inGameNames.join(", ")}: for exclusive full screen, where this window can't show. Change it on the game's page.`
              : "For games in exclusive full screen, where this window can't show: turn on \u201cDraw the overlay inside the game\u201d on the game's page."
          }
        >
          <span className="tabular text-sm text-[var(--color-ink-2)]">
            {view.inGameNames?.length ? `${view.inGameNames.length} game${view.inGameNames.length === 1 ? "" : "s"}` : "None"}
          </span>
        </Row>
        )}
        {!isLinux && (view.rtssRunning || s.rtss) && (
          <Row
            title="Also show in RTSS"
            detail="RivaTuner Statistics Server is running: SessionScope can add its numbers to RTSS's on-screen display, which also reaches exclusive-fullscreen games. Optional."
          >
            <Toggle checked={s.rtss} onChange={(rtss) => save({ rtss })} />
          </Row>
        )}
      </div>
    </section>
  );
}
