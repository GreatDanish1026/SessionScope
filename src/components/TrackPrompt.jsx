import { useEffect, useState } from "react";
import { Gamepad2, Loader2, X } from "lucide-react";

import { answerTrackPrompt, getTrackPrompt, onEvent } from "../services/app";

/**
 * "Track this as a game?" for an unknown app that ran full screen on the GPU.
 * Track (with an editable name), Not a game (never asked again), or close
 * (asked again after SessionScope restarts).
 */
export default function TrackPrompt({ onTracked }) {
  const [prompt, setPrompt] = useState(null);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(null);

  useEffect(() => {
    const load = () =>
      getTrackPrompt().then((p) => {
        setPrompt(p);
        if (p) setName(p.name);
      }, console.error);
    load();
    return onEvent("track-prompt", load);
  }, []);

  if (!prompt) return null;

  async function answer(track) {
    setBusy(true);
    setError(null);
    try {
      const id = await answerTrackPrompt(track, track ? name.trim() || prompt.name : null);
      setPrompt(null);
      if (track && id != null) onTracked?.(id);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section
      className="card relative overflow-hidden px-5 py-4"
      style={{ boxShadow: "inset 0 0 0 1px color-mix(in srgb, var(--color-accent) 45%, transparent)" }}
    >
      <button
        onClick={() => answer(null)}
        disabled={busy}
        title="Ask again later"
        className="absolute right-3 top-3 rounded-md p-1 text-[var(--color-ink-3)] hover:bg-[var(--color-raised)] hover:text-[var(--color-ink)]"
      >
        <X size={15} />
      </button>
      <div className="flex items-start gap-4">
        <div
          className="grid h-11 w-11 shrink-0 place-items-center rounded-xl"
          style={{ background: "color-mix(in srgb, var(--color-accent) 16%, transparent)" }}
        >
          <Gamepad2 size={20} color="var(--color-accent)" />
        </div>
        <div className="min-w-0 flex-1 pr-6">
          <h2 className="text-base font-semibold">Track this as a game?</h2>
          <p className="mt-0.5 text-sm text-[var(--color-ink-2)]">
            <span className="font-medium text-[var(--color-ink)]">{prompt.exe}</span> ran full screen on the GPU for 30 seconds,
            but it is not in your library.
          </p>
          <p className="mt-0.5 truncate text-xs text-[var(--color-ink-3)]" title={prompt.path}>
            {prompt.path}
          </p>
          <div className="mt-3 flex flex-wrap items-center gap-2">
            <input
              value={name}
              onChange={(e) => setName(e.target.value)}
              maxLength={120}
              aria-label="Game name"
              className="w-64 rounded-lg bg-[var(--color-raised)] px-3 py-1.5 text-sm outline-none focus:ring-1 focus:ring-[var(--color-accent)]"
            />
            <button
              onClick={() => answer(true)}
              disabled={busy || !name.trim()}
              className="flex items-center gap-2 rounded-lg bg-[var(--color-accent)] px-3 py-1.5 text-sm font-medium text-white hover:opacity-90 disabled:opacity-50"
            >
              {busy && <Loader2 size={14} className="animate-spin" />}
              Track it
            </button>
            <button
              onClick={() => answer(false)}
              disabled={busy}
              className="rounded-lg px-3 py-1.5 text-sm text-[var(--color-ink-2)] hover:bg-[var(--color-raised)] hover:text-[var(--color-ink)] disabled:opacity-50"
            >
              Not a game
            </button>
          </div>
          {error && (
            <p className="mt-2 text-sm" style={{ color: "var(--color-critical)" }}>
              {error}
            </p>
          )}
        </div>
      </div>
    </section>
  );
}
