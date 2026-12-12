import { useMemo, useRef, useState } from "react";

/*
 * Per-session trend: one point per session (oldest left), one or more series
 * on a single shared y-axis (same unit). Thin 2px lines, 8px markers with a
 * surface ring, recessive grid, a legend plus direct end labels, and a hover
 * crosshair with a tooltip listing every series (text in ink colours; the
 * colour swatch carries identity). A point with `changes` (strings) gets a
 * dashed line before it, and the changes in its tooltip.
 */

const HEIGHT = 220;
const PAD = { top: 16, right: 64, bottom: 28, left: 40 };

function niceMax(v) {
  if (v <= 0) return 10;
  const exp = 10 ** Math.floor(Math.log10(v));
  const n = v / exp;
  const step = n <= 1 ? 1 : n <= 2 ? 2 : n <= 5 ? 5 : 10;
  return step * exp;
}

export default function TrendChart({ points, series, unit, formatX, onSelect }) {
  const box = useRef(null);
  const [width, setWidth] = useState(720);
  const [hover, setHover] = useState(null);

  // Track container width so text stays crisp (no SVG scaling).
  const measure = (el) => {
    if (!el || box.current === el) return;
    box.current = el;
    const observer = new ResizeObserver(([entry]) => setWidth(Math.max(320, entry.contentRect.width)));
    observer.observe(el);
  };

  const { max, ticks } = useMemo(() => {
    const values = points.flatMap((p) => series.map((s) => p[s.key])).filter((v) => v != null);
    const max = niceMax(Math.max(...values, 1) * 1.08);
    return { max, ticks: [0, 0.25, 0.5, 0.75, 1].map((f) => f * max) };
  }, [points, series]);

  const plotW = width - PAD.left - PAD.right;
  const plotH = HEIGHT - PAD.top - PAD.bottom;
  const x = (i) => PAD.left + (points.length === 1 ? plotW / 2 : (i / (points.length - 1)) * plotW);
  const y = (v) => PAD.top + plotH * (1 - v / max);

  function onMove(e) {
    const rect = e.currentTarget.getBoundingClientRect();
    const px = e.clientX - rect.left;
    let best = 0;
    for (let i = 1; i < points.length; i++) if (Math.abs(x(i) - px) < Math.abs(x(best) - px)) best = i;
    setHover(best);
  }

  // Few x labels: first, last and evenly spaced between.
  const labelEvery = Math.max(1, Math.ceil(points.length / Math.max(2, Math.floor(plotW / 110))));
  const last = points.length - 1;
  const marks = points.map((p, i) => (i > 0 && p.changes?.length ? i : null)).filter((i) => i != null);

  return (
    <div>
      <div className="mb-3 flex flex-wrap items-center gap-4 text-xs text-[var(--color-ink-2)]">
        {series.map((s) => (
          <span key={s.key} className="flex items-center gap-2">
            <span className="h-0.5 w-4 rounded-full" style={{ background: s.color, height: 2 }} />
            {s.label}
          </span>
        ))}
        {marks.length > 0 && (
          <span className="flex items-center gap-2">
            <span className="h-3 border-l border-dashed border-[var(--color-ink-3)]" />
            Something changed (hover for what)
          </span>
        )}
      </div>
      <div ref={measure} className="relative">
        <svg
          width={width}
          height={HEIGHT}
          className="block"
          onMouseMove={onMove}
          onMouseLeave={() => setHover(null)}
          onClick={() => hover != null && onSelect?.(points[hover])}
          style={{ cursor: onSelect ? "pointer" : "default" }}
        >
          {ticks.map((t) => (
            <g key={t}>
              <line x1={PAD.left} x2={width - PAD.right} y1={y(t)} y2={y(t)} stroke="var(--color-grid)" strokeWidth="1" />
              <text x={PAD.left - 8} y={y(t) + 4} textAnchor="end" fontSize="11" fill="var(--color-ink-3)" className="tabular">
                {Math.round(t)}
              </text>
            </g>
          ))}
          <line
            x1={PAD.left}
            x2={width - PAD.right}
            y1={y(0)}
            y2={y(0)}
            stroke="var(--color-axis)"
            strokeWidth="1"
          />
          {points.map((p, i) =>
            i % labelEvery === 0 || i === last ? (
              (i === last || last - i >= labelEvery / 2) && (
                <text key={i} x={x(i)} y={HEIGHT - 8} textAnchor="middle" fontSize="11" fill="var(--color-ink-3)">
                  {formatX(p)}
                </text>
              )
            ) : null,
          )}
          {marks.map((i) => (
            <line
              key={`m${i}`}
              x1={(x(i - 1) + x(i)) / 2}
              x2={(x(i - 1) + x(i)) / 2}
              y1={PAD.top}
              y2={y(0)}
              stroke="var(--color-ink-3)"
              strokeWidth="1"
              strokeDasharray="3 3"
            />
          ))}
          {hover != null && (
            <line x1={x(hover)} x2={x(hover)} y1={PAD.top} y2={y(0)} stroke="var(--color-axis)" strokeWidth="1" />
          )}
          {series.map((s) => {
            const pts = points.map((p, i) => (p[s.key] == null ? null : [x(i), y(p[s.key])])).filter(Boolean);
            const lastPoint = [...points].reverse().find((p) => p[s.key] != null);
            return (
              <g key={s.key}>
                {pts.length > 1 && (
                  <polyline
                    points={pts.map((q) => q.join(",")).join(" ")}
                    fill="none"
                    stroke={s.color}
                    strokeWidth="2"
                    strokeLinejoin="round"
                    strokeLinecap="round"
                  />
                )}
                {pts.map(([cx, cy], i) => (
                  <circle key={i} cx={cx} cy={cy} r="4" fill={s.color} stroke="var(--color-card)" strokeWidth="2" />
                ))}
                {lastPoint && (
                  <text
                    x={width - PAD.right + 10}
                    y={y(lastPoint[s.key]) + 4}
                    fontSize="11"
                    fill="var(--color-ink-2)"
                    className="tabular"
                  >
                    {s.short ?? s.label} {Math.round(lastPoint[s.key])}
                  </text>
                )}
              </g>
            );
          })}
        </svg>
        {hover != null && (
          <div
            className="pointer-events-none absolute top-2 z-10 min-w-40 max-w-72 rounded-lg border border-[var(--color-hairline)] bg-[var(--color-raised)] px-3 py-2 text-xs shadow-xl"
            style={{
              left: Math.min(Math.max(x(hover) + 12, 0), width - (points[hover].changes?.length ? 290 : 180)),
            }}
          >
            <div className="mb-1 text-[var(--color-ink-2)]">{points[hover].tooltipTitle ?? formatX(points[hover])}</div>
            {series.map((s) => (
              <div key={s.key} className="flex items-center gap-2">
                <span className="h-2 w-2 rounded-full" style={{ background: s.color }} />
                <span className="flex-1 text-[var(--color-ink-2)]">{s.label}</span>
                <span className="tabular font-medium text-[var(--color-ink)]">
                  {points[hover][s.key] == null ? "—" : `${points[hover][s.key].toFixed(0)} ${unit}`}
                </span>
              </div>
            ))}
            {points[hover].changes?.length > 0 && (
              <div className="mt-1.5 border-t border-[var(--color-hairline)] pt-1.5 text-[var(--color-ink-2)]">
                {points[hover].changes.map((c) => (
                  <div key={c}>{c}</div>
                ))}
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
