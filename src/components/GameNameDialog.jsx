import { useEffect, useRef, useState } from "react";
import { Gamepad2, Loader2 } from "lucide-react";

/**
 * Asks for a game's name (adding a game by its exe, renaming one).
 * `onConfirm(name)` returns a promise; the dialog stays open with its error
 * if it fails.
 */
export default function GameNameDialog({ title, text, initialName = "", confirmLabel = "Save", onConfirm, onClose }) {
  const [name, setName] = useState(initialName);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(null);
  const input = useRef(null);

  useEffect(() => {
    input.current?.select();
    const onKey = (e) => e.key === "Escape" && !busy && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onClose]);

  async function confirm(e) {
    e.preventDefault();
    if (!name.trim()) return;
    setBusy(true);
    setError(null);
    try {
      await onConfirm(name.trim());
      onClose();
    } catch (err) {
      setError(String(err));
      setBusy(false);
    }
  }

  return (
    <div
      className="fixed inset-0 z-50 grid place-items-center bg-black/60 backdrop-blur-sm"
      onMouseDown={(e) => e.target === e.currentTarget && !busy && onClose()}
    >
      <form onSubmit={confirm} className="card w-full max-w-md p-6 shadow-2xl" role="dialog" aria-modal="true">
        <div className="flex items-start gap-4">
          <div
            className="grid h-11 w-11 shrink-0 place-items-center rounded-xl"
            style={{ background: "color-mix(in srgb, var(--color-accent) 16%, transparent)" }}
          >
            <Gamepad2 size={20} color="var(--color-accent)" />
          </div>
          <div className="min-w-0 flex-1">
            <h2 className="text-base font-semibold">{title}</h2>
            {text && <p className="mt-1 break-all text-sm text-[var(--color-ink-2)]">{text}</p>}
          </div>
        </div>
        <label className="mt-5 block text-xs text-[var(--color-ink-3)]">
          Name
          <input
            ref={input}
            value={name}
            onChange={(e) => setName(e.target.value)}
            maxLength={120}
            className="mt-1 w-full rounded-lg bg-[var(--color-raised)] px-3 py-2 text-sm text-[var(--color-ink)] outline-none focus:ring-1 focus:ring-[var(--color-accent)]"
          />
        </label>
        {error && (
          <p className="mt-4 text-sm" style={{ color: "var(--color-critical)" }}>
            {error}
          </p>
        )}
        <div className="mt-6 flex justify-end gap-3">
          <button
            type="button"
            onClick={onClose}
            disabled={busy}
            className="rounded-lg bg-[var(--color-raised)] px-4 py-2 text-sm font-medium hover:bg-[var(--color-axis)] disabled:opacity-50"
          >
            Cancel
          </button>
          <button
            type="submit"
            disabled={busy || !name.trim()}
            className="flex items-center gap-2 rounded-lg bg-[var(--color-accent)] px-4 py-2 text-sm font-medium text-white hover:opacity-90 disabled:opacity-50"
          >
            {busy && <Loader2 size={15} className="animate-spin" />}
            {confirmLabel}
          </button>
        </div>
      </form>
    </div>
  );
}
