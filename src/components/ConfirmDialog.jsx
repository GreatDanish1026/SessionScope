import { useEffect, useState } from "react";
import { Loader2, Trash2 } from "lucide-react";

/**
 * In-app confirmation for destructive actions. `onConfirm` returns a promise;
 * the dialog stays open (with its error) if it fails.
 */
export default function ConfirmDialog({ title, text, confirmLabel = "Delete", onConfirm, onClose }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(null);

  useEffect(() => {
    const onKey = (e) => e.key === "Escape" && !busy && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onClose]);

  async function confirm() {
    setBusy(true);
    setError(null);
    try {
      await onConfirm();
      onClose();
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  }

  return (
    <div
      className="fixed inset-0 z-50 grid place-items-center bg-black/60 backdrop-blur-sm"
      onMouseDown={(e) => e.target === e.currentTarget && !busy && onClose()}
    >
      <div className="card w-full max-w-md p-6 shadow-2xl" role="dialog" aria-modal="true">
        <div className="flex items-start gap-4">
          <div
            className="grid h-11 w-11 shrink-0 place-items-center rounded-xl"
            style={{ background: "color-mix(in srgb, var(--color-critical) 16%, transparent)" }}
          >
            <Trash2 size={20} color="var(--color-critical)" />
          </div>
          <div className="min-w-0">
            <h2 className="text-base font-semibold">{title}</h2>
            <p className="mt-1 text-sm text-[var(--color-ink-2)]">{text}</p>
          </div>
        </div>
        {error && (
          <p className="mt-4 text-sm" style={{ color: "var(--color-critical)" }}>
            {error}
          </p>
        )}
        <div className="mt-6 flex justify-end gap-3">
          <button
            onClick={onClose}
            disabled={busy}
            className="rounded-lg bg-[var(--color-raised)] px-4 py-2 text-sm font-medium hover:bg-[var(--color-axis)] disabled:opacity-50"
          >
            Cancel
          </button>
          <button
            onClick={confirm}
            disabled={busy}
            autoFocus
            className="flex items-center gap-2 rounded-lg px-4 py-2 text-sm font-semibold text-white hover:opacity-90 disabled:opacity-50"
            style={{ background: "var(--color-critical)" }}
          >
            {busy && <Loader2 size={15} className="animate-spin" />}
            {confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}

/** Quiet header button that opens a delete confirmation. */
export function DeleteButton({ label, onClick, disabled, title }) {
  return (
    <button
      onClick={onClick}
      disabled={disabled}
      title={title}
      className="flex items-center gap-2 rounded-lg px-3 py-2 text-sm text-[var(--color-ink-2)] hover:bg-[var(--color-raised)] hover:text-[var(--color-critical)] disabled:pointer-events-none disabled:opacity-40"
    >
      <Trash2 size={15} /> {label}
    </button>
  );
}
