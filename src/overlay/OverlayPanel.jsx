import { useEffect, useRef } from "react";

/*
 * The in-game overlay's content. No box by default: text and lines float over
 * the game, each with a soft dark halo so they stay readable on bright and
 * dark scenes alike. An optional backdrop (settings.opacity > 0) adds a
 * translucent panel behind it.
 *
 * Colours follow the app's metric palette (FPS blue, frame time orange, GPU
 * aqua, CPU magenta, temperature red, VRAM violet, RAM green); numbers stay in
 * white ink, the coloured dot or bar beside them carries identity.
 */

// Crisp outline drawn behind the fill (paint-order), plus a tight drop shadow:
// readable on white snow and black caves alike, without a blurry smear.
const OUTLINE = {
  WebkitTextStroke: "2px rgb(0 0 0 / 0.85)",
  paintOrder: "stroke fill",
  textShadow: "0 1px 3px rgb(0 0 0 / 0.55)", letterSpacing: "0.01em",
};
const SCALE = { small: 0.85, medium: 1, large: 1.25 };

const num = (v, digits = 0) => (v == null || Number.isNaN(v) ? "—" : v.toFixed(digits));
const gb = (mb) => (mb == null ? "—" : (mb / 1024).toFixed(1));

/** "3.6 / 16 GB": used, and the total when known (whole GB unless small). */
function Memory({ used, total }) {
  const t = total == null ? null : total / 1024;
  return (
    <span className="tabular font-semibold">
      {gb(used)}
      {t != null && (
        <span>
          {" / "}
          {t >= 10 ? Math.round(t) : t.toFixed(1)}
        </span>
      )}
      <Unit>GB</Unit>
    </span>
  );
}

function median(values) {
  if (!values.length) return null;
  const s = [...values].sort((a, b) => a - b);
  return s[Math.floor(s.length / 2)];
}

/** Frame-time line: newest on the right, spikes (> 2.5x median) marked in red. */
function FrameGraph({ frames, width, height }) {
  const canvas = useRef(null);

  useEffect(() => {
    const el = canvas.current;
    if (!el) return;
    const dpr = window.devicePixelRatio || 1;
    el.width = Math.round(width * dpr);
    el.height = Math.round(height * dpr);
    const g = el.getContext("2d");
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, width, height);
    if (frames.length < 2) return;

    const mid = median(frames);
    const top = Math.max(mid * 2.5, 10);
    const pad = 2;
    const x = (i) => (i / (frames.length - 1)) * width;
    const y = (ms) => pad + (height - pad * 2) * (1 - Math.min(ms, top) / top);

    // Median guide.
    g.strokeStyle = "rgb(255 255 255 / 0.18)";
    g.lineWidth = 1;
    g.setLineDash([3, 4]);
    g.beginPath();
    g.moveTo(0, y(mid));
    g.lineTo(width, y(mid));
    g.stroke();
    g.setLineDash([]);

    const path = () => {
      g.beginPath();
      frames.forEach((ms, i) => (i ? g.lineTo(x(i), y(ms)) : g.moveTo(x(i), y(ms))));
    };
    // Soft fill under the line.
    const fill = g.createLinearGradient(0, 0, 0, height);
    fill.addColorStop(0, "rgb(248 106 43 / 0.28)");
    fill.addColorStop(1, "rgb(248 106 43 / 0)");
    path();
    g.lineTo(width, height);
    g.lineTo(0, height);
    g.closePath();
    g.fillStyle = fill;
    g.fill();
    // Dark halo, then the line.
    g.lineJoin = "round";
    g.lineCap = "round";
    path();
    g.strokeStyle = "rgb(0 0 0 / 0.6)";
    g.lineWidth = 4;
    g.stroke();
    path();
    g.strokeStyle = "#f86a2b";
    g.lineWidth = 2;
    g.stroke();

    // Spikes.
    frames.forEach((ms, i) => {
      if (ms > mid * 2.5 && ms > mid + 10) {
        g.fillStyle = "rgb(0 0 0 / 0.7)";
        g.beginPath();
        g.arc(x(i), y(ms), 4, 0, Math.PI * 2);
        g.fill();
        g.fillStyle = "#ff5c5c";
        g.beginPath();
        g.arc(x(i), y(ms), 2.75, 0, Math.PI * 2);
        g.fill();
      }
    });
  }, [frames, width, height]);

  return <canvas ref={canvas} style={{ width, height, display: "block" }} />;
}

function Bar({ value, color, width = 54 }) {
  const pct = Math.max(0, Math.min(100, value ?? 0));
  return (
    <span
      className="inline-block overflow-hidden rounded-full align-middle"
      style={{ width, height: 5, background: "rgb(0 0 0 / 0.55)", boxShadow: "0 0 0 1px rgb(255 255 255 / 0.12)" }}
    >
      <span className="block h-full rounded-full" style={{ width: `${pct}%`, background: color, transition: "width 400ms" }} />
    </span>
  );
}

function Dot({ color }) {
  return (
    <span
      className="inline-block h-2 w-2 shrink-0 rounded-full"
      style={{ background: color, boxShadow: "0 0 0 1.5px rgb(0 0 0 / 0.6)" }}
    />
  );
}

function Label({ children }) {
  return <span className="text-[10px] font-bold uppercase tracking-[0.08em] text-white">{children}</span>;
}

function Unit({ children }) {
  return <span className="ml-0.5 text-[10px] font-semibold text-white">{children}</span>;
}

function HardwareRow({ color, label, children }) {
  return (
    <div className="flex items-center gap-2 whitespace-nowrap">
      <Dot color={color} />
      <span className="w-9">
        <Label>{label}</Label>
      </span>
      {children}
    </div>
  );
}

function FullLayout({ data, s }) {
  const g = data.game;
  const sys = g.system ?? {};
  const gpu = sys.gpu ?? {};
  const proc = g.process ?? {};
  return (
    <div className="flex w-[232px] flex-col gap-2">
      <div className="flex items-center gap-1.5">
        <span
          className="h-1.5 w-1.5 rounded-full"
          style={{ background: "linear-gradient(135deg, #3b9cff, #9a80fb 55%, #f04f95)" }}
        />
        <span className="truncate text-[10px] font-bold uppercase tracking-[0.12em] text-white">{g.name}</span>
      </div>

      <div className="flex items-end justify-between">
        <div className="flex items-baseline gap-1.5">
          <span className="tabular text-[40px] font-semibold leading-[0.9] tracking-tight text-white">
            {num(data.fps)}
          </span>
          <span className="text-[11px] font-bold tracking-wider" style={{ color: "#5aaeff" }}>
            FPS
          </span>
        </div>
        <div className="text-right leading-tight">
          <div className="tabular text-[13px] font-semibold text-white">
            {num(data.frameMs, 1)}
            <Unit>ms</Unit>
          </div>
          {s.showLows && (
            <div className="tabular text-[11px] font-semibold text-white">
              1% low <span className="font-semibold text-white">{num(g.low1pctFps)}</span>
            </div>
          )}
        </div>
      </div>

      {s.showGraph && <FrameGraph frames={data.frames} width={232} height={40} />}

      {(s.showGpu || s.showCpu || s.showMemory) && (
        <div className="flex flex-col gap-1.5 text-[12px] text-white">
          {s.showGpu && (
            <HardwareRow color="#12b893" label="GPU">
              <span className="tabular w-9 font-semibold">
                {num(gpu.pct)}
                <Unit>%</Unit>
              </span>
              <Bar value={gpu.pct} color="#12b893" />
              <span className="tabular ml-auto font-semibold">
                {num(gpu.tempC)}
                <Unit>°C</Unit>
              </span>
              {gpu.powerW != null && (
                <span className="tabular w-12 text-right font-semibold">
                  {num(gpu.powerW)}
                  <Unit>W</Unit>
                </span>
              )}
            </HardwareRow>
          )}
          {s.showCpu && (
            <HardwareRow color="#f04f95" label="CPU">
              <span className="tabular w-9 font-semibold">
                {num(sys.cpuPct)}
                <Unit>%</Unit>
              </span>
              <Bar value={sys.cpuPct} color="#f04f95" />
              {sys.cpuTempC != null ? (
                <>
                  <span className="tabular ml-auto font-semibold">
                    {num(sys.cpuTempC)}
                    <Unit>°C</Unit>
                  </span>
                  <span className="tabular w-12 text-right font-semibold">
                    {num(sys.cpuMaxCorePct)}
                    <Unit>%</Unit>
                  </span>
                </>
              ) : (
                <span className="tabular ml-auto font-semibold text-white">
                  core <span className="text-white">{num(sys.cpuMaxCorePct)}</span>
                  <Unit>%</Unit>
                </span>
              )}
            </HardwareRow>
          )}
          {s.showMemory && (
            <HardwareRow color="#9a80fb" label="VRAM">
              <Memory used={gpu.vramUsedMb} total={gpu.vramTotalMb} />
              <span className="ml-auto flex items-center gap-1.5">
                <Dot color="#22b845" />
                <Label>RAM</Label>
                <Memory used={sys.ramUsedMb} total={sys.ramTotalMb} />
              </span>
            </HardwareRow>
          )}
        </div>
      )}
      {g.gpuLimit && (
        <div className="text-[10px] font-semibold uppercase tracking-wider" style={{ color: "#fbb315" }}>
          GPU {g.gpuLimit}
        </div>
      )}
    </div>
  );
}

function Segment({ color, children }) {
  return (
    <span className="flex items-center gap-1.5 whitespace-nowrap">
      {color && <Dot color={color} />}
      {children}
    </span>
  );
}

/** One line: the compact layout, and every center position. */
function CompactLayout({ data, s, centered }) {
  const g = data.game;
  const sys = g.system ?? {};
  const gpu = sys.gpu ?? {};
  const sep = <span className="h-3.5 w-0.5 rounded bg-white" style={{ boxShadow: "0 0 0 1px rgb(0 0 0 / 0.85)" }} />;
  return (
    <div className="flex items-center gap-3 text-[13px] text-white">
      {centered && (
        <>
          <Segment>
            <span
              className="h-1.5 w-1.5 rounded-full"
              style={{ background: "linear-gradient(135deg, #3b9cff, #9a80fb 55%, #f04f95)" }}
            />
            <span className="max-w-48 truncate text-[10px] font-bold uppercase tracking-[0.12em]">{g.name}</span>
          </Segment>
          {sep}
        </>
      )}
      <Segment>
        <span className="tabular text-[17px] font-semibold">{num(data.fps)}</span>
        <span className="text-[10px] font-bold tracking-wider" style={{ color: "#5aaeff" }}>
          FPS
        </span>
      </Segment>
      <Segment>
        <span className="tabular font-semibold">{num(data.frameMs, 1)}</span>
        <Unit>ms</Unit>
      </Segment>
      {s.showLows && (
        <Segment>
          <Label>1%</Label>
          <span className="tabular font-semibold">{num(g.low1pctFps)}</span>
        </Segment>
      )}
      {s.showGraph && <FrameGraph frames={data.frames.slice(-90)} width={84} height={20} />}
      {s.showGpu && (
        <>
          {sep}
          <Segment color="#12b893">
            <Label>GPU</Label>
            <span className="tabular font-semibold">
              {num(gpu.pct)}
              <Unit>%</Unit>
            </span>
            <span className="tabular font-semibold">
              {num(gpu.tempC)}
              <Unit>°C</Unit>
            </span>
          </Segment>
        </>
      )}
      {s.showCpu && (
        <>
          {sep}
          <Segment color="#f04f95">
            <Label>CPU</Label>
            <span className="tabular font-semibold">
              {num(sys.cpuPct)}
              <Unit>%</Unit>
            </span>
            {sys.cpuTempC != null && (
              <span className="tabular font-semibold">
                {num(sys.cpuTempC)}
                <Unit>°C</Unit>
              </span>
            )}
          </Segment>
        </>
      )}
      {s.showMemory && (
        <>
          {sep}
          <Segment color="#9a80fb">
            <Label>VRAM</Label>
            <Memory used={gpu.vramUsedMb} total={gpu.vramTotalMb} />
          </Segment>
          <Segment color="#22b845">
            <Label>RAM</Label>
            <Memory used={sys.ramUsedMb} total={sys.ramTotalMb} />
          </Segment>
        </>
      )}
    </div>
  );
}

/** Overlay content; `data` is an overlay-data payload (or a preview sample). */
export default function OverlayPanel({ data, panelRef }) {
  const s = data.settings;
  const backdrop = s.opacity > 0;
  const centered = s.corner?.endsWith("center");
  const inline = centered || s.layout === "compact";
  return (
    <div ref={panelRef} className="inline-block" style={{ zoom: SCALE[s.size] ?? 1 }}>
      <div
        className="relative"
        style={{
          padding: backdrop ? (inline ? "8px 14px" : "12px 14px") : 4,
          borderRadius: 14,
          background: backdrop ? `rgb(10 13 19 / ${s.opacity})` : "transparent",
          boxShadow: backdrop ? "inset 0 0 0 1px rgb(255 255 255 / 0.08)" : "none",
          ...OUTLINE,
          fontFamily: '"Segoe UI Variable Display", "Segoe UI", system-ui, sans-serif',
        }}
      >
        {inline ? <CompactLayout data={data} s={s} centered={centered} /> : <FullLayout data={data} s={s} />}
      </div>
    </div>
  );
}

/** Realistic sample for the Settings preview. */
export function sampleData(settings) {
  const frames = Array.from({ length: 180 }, (_, i) => {
    const wobble = 8.33 + Math.sin(i / 7) * 0.35 + ((i * 37) % 11) * 0.04;
    return i === 132 ? 31 : i === 64 ? 22 : wobble;
  });
  return {
    fps: 119.6,
    frameMs: 8.3,
    frames,
    settings,
    game: {
      name: "Resonance: A Plague Tale Legacy",
      low1pctFps: 96,
      gpuLimit: null,
      system: {
        cpuPct: 48,
        cpuMaxCorePct: 77,
        cpuTempC: 71,
        ramUsedMb: 20580,
        ramTotalMb: 65536,
        gpu: { pct: 91, tempC: 66, powerW: 312, vramUsedMb: 14630, vramTotalMb: 16303 },
      },
      process: { cpuPct: 30, ramMb: 5260 },
    },
  };
}
