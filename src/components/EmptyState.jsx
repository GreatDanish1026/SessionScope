/**
 * Shared empty state: tinted icon, a title that says what is missing, one line
 * on what fills it, and an optional action. `compact` fits inside a card.
 */
export default function EmptyState({ icon: Icon, color = "var(--color-accent)", title, text, action, compact = false }) {
  return (
    <div className={`flex flex-col items-center text-center ${compact ? "px-6 py-8" : "card px-8 py-14"}`}>
      <div
        className="grid h-14 w-14 place-items-center rounded-2xl"
        style={{ background: `color-mix(in srgb, ${color} 16%, transparent)` }}
      >
        <Icon size={26} color={color} />
      </div>
      <div className="mt-4 text-base font-semibold">{title}</div>
      {text && <p className="mt-1 max-w-md text-sm text-[var(--color-ink-2)]">{text}</p>}
      {action && <div className="mt-5">{action}</div>}
    </div>
  );
}

/** Secondary button used by empty-state actions. */
export function EmptyAction({ onClick, children }) {
  return (
    <button
      onClick={onClick}
      className="rounded-lg bg-[var(--color-raised)] px-4 py-2 text-sm font-medium hover:bg-[var(--color-axis)]"
    >
      {children}
    </button>
  );
}
