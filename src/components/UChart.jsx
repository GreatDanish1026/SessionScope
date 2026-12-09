import { useEffect, useRef } from "react";
import uPlot from "uplot";
import "uplot/dist/uPlot.min.css";

/*
 * Thin React wrapper around uPlot for the session timeline. Every chart in a
 * group shares a cursor (`syncKey`) so hovering one shows the same second in
 * all of them; the legend under each chart shows the values at the cursor.
 * Colours are resolved from CSS variables because uPlot draws on a canvas.
 */

export const AXIS_SIZE = 52;

export function cssVar(value) {
  const m = /^var\((--[^)]+)\)$/.exec(value ?? "");
  return m ? getComputedStyle(document.documentElement).getPropertyValue(m[1]).trim() : value;
}

export function formatClock(seconds) {
  const s = Math.max(0, Math.round(seconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const pad = (n) => String(n).padStart(2, "0");
  return h ? `${h}:${pad(m)}:${pad(s % 60)}` : `${m}:${pad(s % 60)}`;
}

function axis(extra = {}) {
  return {
    stroke: cssVar("var(--color-ink-3)"),
    grid: { stroke: cssVar("var(--color-grid)"), width: 1 },
    ticks: { show: false },
    font: '11px "Segoe UI Variable Text", "Segoe UI", sans-serif',
    size: AXIS_SIZE,
    ...extra,
  };
}

/**
 * series: [{ label, color, values, unit, digits, dash, fill, points, width }]
 * x: seconds array. yRange: [min, max] or undefined for auto (min 0).
 */
export default function UChart({ x, series, height = 150, syncKey, yRange, unit = "", showXAxis = false }) {
  const box = useRef(null);
  const plot = useRef(null);

  useEffect(() => {
    if (!box.current) return;
    const fmt = (s) => (v) => (v == null ? "—" : `${v.toFixed(s.digits ?? 0)}${s.unit ?? unit ? ` ${s.unit ?? unit}` : ""}`);
    const opts = {
      width: box.current.clientWidth,
      height,
      padding: [8, 12, showXAxis ? 0 : 4, 0],
      cursor: {
        sync: syncKey ? { key: syncKey } : undefined,
        points: { size: 7, width: 2, stroke: cssVar("var(--color-card)") },
        drag: { x: true, y: false, setScale: true },
      },
      legend: { live: true },
      scales: {
        x: { time: false },
        y: { range: (u, min, max) => yRange ?? [Math.min(0, min), max > 0 ? max * 1.08 : 1] },
      },
      axes: [
        axis({ show: showXAxis, values: (u, ticks) => ticks.map(formatClock), size: showXAxis ? 28 : 0, grid: { show: false } }),
        axis({ values: (u, ticks) => ticks.map((t) => (Math.abs(t) >= 1000 ? `${(t / 1000).toFixed(1)}k` : `${+t.toFixed(1)}`)) }),
      ],
      series: [
        { label: "Time", value: (u, v) => (v == null ? "—" : formatClock(v)) },
        ...series.map((s) => {
          const color = cssVar(s.color);
          return {
            label: s.label,
            stroke: color,
            width: s.width ?? 2,
            dash: s.dash,
            fill: s.fill ? `${color}22` : undefined,
            spanGaps: false,
            value: (u, v) => fmt(s)(v),
            points: s.points
              ? { show: true, size: s.points, fill: color, stroke: cssVar("var(--color-card)"), width: 2 }
              : { show: false },
            paths: s.points ? () => null : undefined,
          };
        }),
      ],
    };
    const data = [x, ...series.map((s) => s.values)];
    plot.current = new uPlot(opts, data, box.current);
    const observer = new ResizeObserver(() => {
      if (plot.current && box.current) plot.current.setSize({ width: box.current.clientWidth, height });
    });
    observer.observe(box.current);
    return () => {
      observer.disconnect();
      plot.current?.destroy();
      plot.current = null;
    };
  }, [x, series, height, syncKey, yRange, unit, showXAxis]);

  return <div ref={box} className="uchart w-full" />;
}
