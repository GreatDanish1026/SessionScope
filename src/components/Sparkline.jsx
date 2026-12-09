import { useId, useMemo, useState } from "react";

/**
 * Live FPS line: one point per second, gaps where no frames arrived.
 * 2px line in the metric colour over a soft gradient, recessive baseline,
 * hover crosshair with the value (text in ink colours, not the series colour).
 */
export default function Sparkline({ values, color = "var(--metric-fps)", height = 64, unit = "fps" }) {
  const gradientId = useId();
  const [hover, setHover] = useState(null);
  const width = 600; // viewBox units; scales to the container
  const pad = 4;

  const { segments, max, points } = useMemo(() => {
    const present = values.filter((v) => v != null);
    const max = present.length ? Math.max(...present) * 1.1 : 1;
    const step = values.length > 1 ? width / (values.length - 1) : width;
    const points = values.map((v, i) =>
      v == null ? null : { x: i * step, y: pad + (height - pad * 2) * (1 - v / max), v },
    );
    const segments = [];
    let current = [];
    for (const p of points) {
      if (p) current.push(p);
      else if (current.length) {
        segments.push(current);
        current = [];
      }
    }
    if (current.length) segments.push(current);
    return { segments, max, points };
  }, [values, height]);

  function onMove(event) {
    const rect = event.currentTarget.getBoundingClientRect();
    const index = Math.round(((event.clientX - rect.left) / rect.width) * (values.length - 1));
    setHover(points[index] ? { ...points[index], index } : null);
  }

  if (!segments.length) {
    return (
      <div className="grid place-items-center text-xs text-[var(--color-ink-3)]" style={{ height }}>
        Waiting for frames…
      </div>
    );
  }

  const secondsAgo = hover ? values.length - 1 - hover.index : 0;
  return (
    <div className="relative" onMouseMove={onMove} onMouseLeave={() => setHover(null)}>
      <svg viewBox={`0 0 ${width} ${height}`} preserveAspectRatio="none" className="block w-full" style={{ height }}>
        <defs>
          <linearGradient id={gradientId} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0" stopColor={color} stopOpacity="0.35" />
            <stop offset="1" stopColor={color} stopOpacity="0" />
          </linearGradient>
        </defs>
        <line x1="0" x2={width} y1={height - 0.5} y2={height - 0.5} stroke="var(--color-grid)" strokeWidth="1" />
        {segments.map((seg, i) => {
          const line = seg.map((p) => `${p.x},${p.y}`).join(" ");
          const area = `${seg[0].x},${height} ${line} ${seg[seg.length - 1].x},${height}`;
          return (
            <g key={i}>
              <polygon points={area} fill={`url(#${gradientId})`} />
              <polyline
                points={line}
                fill="none"
                stroke={color}
                strokeWidth="2"
                strokeLinejoin="round"
                strokeLinecap="round"
                vectorEffect="non-scaling-stroke"
              />
            </g>
          );
        })}
        {hover && (
          <line
            x1={hover.x}
            x2={hover.x}
            y1="0"
            y2={height}
            stroke="var(--color-axis)"
            strokeWidth="1"
            vectorEffect="non-scaling-stroke"
          />
        )}
      </svg>
      {hover && (
        <>
          <span
            className="pointer-events-none absolute h-2.5 w-2.5 -translate-x-1/2 -translate-y-1/2 rounded-full"
            style={{
              left: `${(hover.x / width) * 100}%`,
              top: hover.y,
              background: color,
              boxShadow: "0 0 0 2px var(--color-card)",
            }}
          />
          <div
            className="pointer-events-none absolute -top-9 -translate-x-1/2 whitespace-nowrap rounded-md bg-[var(--color-raised)] px-2 py-1 text-xs shadow-lg"
            style={{ left: `${(hover.x / width) * 100}%` }}
          >
            <span className="tabular font-semibold text-[var(--color-ink)]">{hover.v.toFixed(0)}</span>{" "}
            <span className="text-[var(--color-ink-2)]">
              {unit} · {secondsAgo === 0 ? "now" : `${secondsAgo} s ago`}
            </span>
          </div>
        </>
      )}
      <div className="pointer-events-none absolute -top-5 left-0 text-[10px] uppercase tracking-wider text-[var(--color-ink-3)]">
        Last 2 min · peak <span className="tabular">{Math.round(max / 1.1)}</span> {unit}
      </div>
    </div>
  );
}
