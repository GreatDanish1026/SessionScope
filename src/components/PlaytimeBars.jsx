import { useMemo, useRef, useState } from "react";

import { formatDuration } from "../lib/format";

/*
 * Play time per day over the last N days: single series (accent), thin bars
 * with 2px gaps and rounded tops anchored to the baseline, hover tooltip.
 */

const HEIGHT = 120;
const DAY = 86_400_000;

function startOfDay(ms) {
  const d = new Date(ms);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

export default function PlaytimeBars({ sessions, days = 30 }) {
  const [hover, setHover] = useState(null);
  const box = useRef(null);
  const [width, setWidth] = useState(720);
  const measure = (el) => {
    if (!el || box.current === el) return;
    box.current = el;
    new ResizeObserver(([entry]) => setWidth(Math.max(320, entry.contentRect.width))).observe(el);
  };

  const bars = useMemo(() => {
    const today = startOfDay(Date.now());
    const list = Array.from({ length: days }, (_, i) => ({ day: today - (days - 1 - i) * DAY, ms: 0 }));
    for (const s of sessions) {
      // Split sessions that cross midnight between the two days.
      let start = s.startedAt;
      while (start < s.endedAt) {
        const dayStart = startOfDay(start);
        const end = Math.min(s.endedAt, dayStart + DAY);
        const index = Math.round((dayStart - list[0].day) / DAY);
        if (index >= 0 && index < days) list[index].ms += end - start;
        start = end;
      }
    }
    return list;
  }, [sessions, days]);

  const max = Math.max(...bars.map((b) => b.ms), 1);
  const gap = 2;
  const barW = (width - gap * (days - 1)) / days;
  const label = (ms) => new Date(ms).toLocaleDateString(undefined, { day: "numeric", month: "short" });

  return (
    <div ref={measure} className="relative">
      <svg width={width} height={HEIGHT + 20} className="block" onMouseLeave={() => setHover(null)}>
        <line x1="0" x2={width} y1={HEIGHT + 0.5} y2={HEIGHT + 0.5} stroke="var(--color-axis)" />
        {bars.map((b, i) => {
          const h = b.ms ? Math.max(3, (b.ms / max) * (HEIGHT - 8)) : 0;
          const x = i * (barW + gap);
          return (
            <g key={b.day} onMouseEnter={() => setHover(i)}>
              <rect x={x} y={0} width={barW} height={HEIGHT} fill="transparent" />
              {h > 0 && (
                <path
                  d={`M${x},${HEIGHT} V${HEIGHT - h + 4} q0,-4 4,-4 H${x + barW - 4} q4,0 4,4 V${HEIGHT} Z`}
                  fill="var(--color-accent)"
                  opacity={hover == null || hover === i ? 1 : 0.55}
                />
              )}
            </g>
          );
        })}
        <text x="0" y={HEIGHT + 16} fontSize="11" fill="var(--color-ink-3)">
          {label(bars[0].day)}
        </text>
        <text x={width} y={HEIGHT + 16} fontSize="11" fill="var(--color-ink-3)" textAnchor="end">
          Today
        </text>
      </svg>
      {hover != null && (
        <div
          className="pointer-events-none absolute -top-2 z-10 rounded-lg border border-[var(--color-hairline)] bg-[var(--color-raised)] px-3 py-1.5 text-xs shadow-xl"
          style={{ left: Math.min(hover * (barW + gap), width - 140) }}
        >
          <span className="text-[var(--color-ink-2)]">{label(bars[hover].day)}</span>{" "}
          <span className="tabular font-medium">{bars[hover].ms ? formatDuration(bars[hover].ms) : "not played"}</span>
        </div>
      )}
    </div>
  );
}
