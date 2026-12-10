// Each store keeps one identity colour (categorical slots, fixed order).
export const STORES = {
  steam: { label: "Steam", color: "var(--color-series-1)" },
  epic: { label: "Epic", color: "var(--color-series-7)" },
  gog: { label: "GOG", color: "var(--color-series-5)" },
  ea: { label: "EA", color: "var(--color-series-8)" },
  ubisoft: { label: "Ubisoft", color: "var(--color-series-3)" },
  xbox: { label: "Xbox", color: "var(--color-series-6)" },
  folder: { label: "Folder", color: "var(--color-ink-3)" },
  manual: { label: "Added", color: "var(--color-ink-2)" },
};

export function storeInfo(store) {
  return STORES[store] ?? { label: store, color: "var(--color-ink-3)" };
}

/** Coloured dot + neutral label: identity never by colour alone. */
export default function StoreBadge({ store }) {
  const { label, color } = storeInfo(store);
  return (
    <span className="inline-flex items-center gap-1.5 rounded-full bg-[var(--color-raised)] px-2.5 py-0.5 text-xs text-[var(--color-ink-2)]">
      <span className="h-2 w-2 rounded-full" style={{ background: color, boxShadow: `0 0 8px ${color}` }} />
      {label}
    </span>
  );
}
