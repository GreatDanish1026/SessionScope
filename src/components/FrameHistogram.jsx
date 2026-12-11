import { useMemo, useRef, useState } from "react";

/*
 * Frame-time distribution: share of frames per frame-time bin (single series,
 * thin bars, 2px gaps, rounded tops), median and 99th-percentile guides with
 * direct labels, and an optional comparison session drawn as an outline step
 * line in its own colour. Hover shows the bin and both shares.
 */

const HEIGHT = 170;

function percentileOf(counts, bucket, p) {
  const total = counts.reduce((a, b) => a + b, 0);
  if (!total) return null;
  const rank = total * p;
  let seen = 0;
  for (let i = 0; i < counts.length; i++) {
    seen += counts[i];
    if (seen >= rank) return (i + 0.5) * bucket;
  }
  return counts.length * bucket;
}

/** Re-bins 0.1 ms counts to `binMs` up to `maxMs`; slower frames go to the last bin. */
function rebin(h, binMs, maxMs) {
  const per = Math.max(1, Math.round(binMs / h.bucketMs));
  const bins = Math.ceil(maxMs / binMs);
  const out = new Array(bins + 1).fill(0);
  h.counts.forEach((c, i) => {
    const b = Math.floor(i / per);
    out[Math.min(b, bins)] += c;
  });
  out[bins] += h.overflowCount;
  const total = out.reduce((a, b) => a + b, 0) || 1;
  return out.map((c) => (c / total) * 100);
}

export default function FrameHistogram({ histogram, compare, color = "var(--metric-frametime)", compareColor = "var(--color-series-4)" }) {
  const [hover, setHover] = useState(null);
  const box = useRef(null);
  const [width, setWidth] = useState(720);
  const measure = (el) => {
    if (!el || box.current === el) return;
    box.current = el;
    new ResizeObserver(([e]) => setWidth(Math.max(320, e.contentRect.width))).observe(el);
  };

  const model = useMemo(() => {
    const p999 = Math.max(
      percentileOf(histogram.counts, histogram.bucketMs, 0.999) ?? 20,
      compare ? percentileOf(compare.counts, compare.bucketMs, 0.999) ?? 0 : 0,
    );
    const maxMs = Math.min(250, Math.max(10, p999 * 1.25));
    const binMs = [0.25, 0.5, 1, 2, 5].find((b) => maxMs / b <= 70) ?? 5;
    return {
      binMs,
      maxMs: Math.ceil(maxMs / binMs) * binMs,
      bars: rebin(histogram, binMs, maxMs),
      other: compare ? rebin(compare, binMs, maxMs) : null,
      median: percentileOf(histogram.counts, histogram.bucketMs, 0.5),
      p99: percentileOf(histogram.counts, histogram.bucketMs, 0.99),
    };
  }, [histogram, compare]);

  const left = 44;
  const plotW = width - left;
  const n = model.bars.length;
  const gap = n > 50 ? 1 : 2;
  const barW = (plotW - gap * (n - 1)) / n;
  const peak = Math.max(...model.bars, ...(model.other ?? [0]), 1) * 1.05;
  const raw = peak / 4;
  const mag = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 2.5, 5, 10].map((m) => m * mag).find((s) => s >= raw);
  const top = Math.ceil(peak / step) * step;
  const y = (v) => HEIGHT - (v / top) * (HEIGHT - 36);
  const xOf = (ms) => left + (ms / model.binMs) * (barW + gap);
  const ticks = Array.from({ length: Math.round(top / step) }, (_, i) => (i + 1) * step);

  return (
    <div ref={measure} className="relative min-w-0 overflow-hidden" onMouseLeave={() => setHover(null)}>
      <svg width={width} height={HEIGHT + 24} className="block">
        {ticks.map((t) => (
          <g key={t}>
            <line x1={left} x2={width} y1={y(t)} y2={y(t)} stroke="var(--color-grid)" />
            <text x={left - 8} y={y(t) + 4} textAnchor="end" fontSize="11" fill="var(--color-ink-3)">
              {+t.toFixed(1)}%
            </text>
          </g>
        ))}
        {model.bars.map((v, i) => {
          const h = HEIGHT - y(v);
          const x = left + i * (barW + gap);
          return (
            <g key={i} onMouseEnter={() => setHover(i)}>
              <rect x={x} y={0} width={barW + gap} height={HEIGHT} fill="transparent" />
              {h > 0.5 && (
                <rect
                  x={x}
                  y={HEIGHT - h}
                  width={barW}
                  height={h}
                  rx={Math.min(3, barW / 2)}
                  fill={color}
                  opacity={hover == null || hover === i ? 1 : 0.6}
                />
              )}
            </g>
          );
        })}
        {model.other && (
          <path
            d={model.other
              .map((v, i) => {
                const x = left + i * (barW + gap);
                return `${i ? "L" : "M"}${x},${y(v)} L${x + barW + gap},${y(v)}`;
              })
              .join(" ")}
            fill="none"
            stroke={compareColor}
            strokeWidth="2"
          />
        )}
        <line x1={left} x2={width} y1={HEIGHT + 0.5} y2={HEIGHT + 0.5} stroke="var(--color-axis)" />
        {[
          ["median", model.median, 12],
          // Second row when the two guides are too close for both labels on one line.
          ["99th", model.p99, model.median != null && model.p99 != null && xOf(model.p99) - xOf(model.median) < 120 ? 27 : 12],
        ].map(([label, ms, ty]) =>
          ms == null ? null : (
            <g key={label}>
              <line x1={xOf(ms)} x2={xOf(ms)} y1={ty - 2} y2={HEIGHT} stroke="var(--color-ink-2)" strokeDasharray="3 3" />
              <text x={xOf(ms) + 4} y={ty} fontSize="11" fill="var(--color-ink-2)">
                {label} {ms.toFixed(1)} ms
              </text>
            </g>
          ),
        )}
        {[0, 0.25, 0.5, 0.75].map((f) => {
          const ms = Math.round(model.maxMs * f);
          return (
            <text key={f} x={xOf(ms)} y={HEIGHT + 16} fontSize="11" fill="var(--color-ink-3)" textAnchor="middle">
              {ms} ms
            </text>
          );
        })}
        <text x={width} y={HEIGHT + 16} fontSize="11" fill="var(--color-ink-3)" textAnchor="end">
          ≥ {model.maxMs} ms
        </text>
      </svg>
      {hover != null && (
        <div
          className="pointer-events-none absolute top-0 z-10 rounded-lg border border-[var(--color-hairline)] bg-[var(--color-raised)] px-3 py-2 text-xs shadow-xl"
          style={{ left: Math.min(left + hover * (barW + gap) + 12, width - 190) }}
        >
          <div className="mb-1 text-[var(--color-ink-2)]">
            {hover === n - 1 ? `${model.maxMs} ms or slower` : `${(hover * model.binMs).toFixed(2)}–${((hover + 1) * model.binMs).toFixed(2)} ms`}
          </div>
          <div className="flex items-center gap-2">
            <span className="h-2 w-2 rounded-full" style={{ background: color }} />
            <span className="flex-1 text-[var(--color-ink-2)]">This session</span>
            <span className="tabular font-medium">{model.bars[hover].toFixed(2)}%</span>
          </div>
          {model.other && (
            <div className="flex items-center gap-2">
              <span className="h-2 w-2 rounded-full" style={{ background: compareColor }} />
              <span className="flex-1 text-[var(--color-ink-2)]">Compared</span>
              <span className="tabular font-medium">{model.other[hover].toFixed(2)}%</span>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
