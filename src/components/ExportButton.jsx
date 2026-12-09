import { useState } from "react";
import { save } from "@tauri-apps/plugin-dialog";
import { CheckCircle2, Download, Loader2 } from "lucide-react";

const FILTERS = [
  { name: "CSV spreadsheet", extensions: ["csv"] },
  { name: "JSON", extensions: ["json"] },
];

/** File names Windows accepts. */
export function safeName(text) {
  return text.replace(/[<>:"/\\|?*\u0000-\u001f]/g, "").replace(/\s+/g, " ").trim();
}

/**
 * Asks where to save (CSV or JSON, by the chosen extension) and runs
 * `run(path)`, which resolves to a count for the confirmation.
 */
export default function ExportButton({ label = "Export", defaultName, run, describe }) {
  const [state, setState] = useState(null);

  async function click() {
    const path = await save({ defaultPath: `${safeName(defaultName)}.csv`, filters: FILTERS });
    if (!path) return;
    setState({ busy: true });
    try {
      const n = await run(path);
      setState({ done: describe(n, path) });
      setTimeout(() => setState(null), 6000);
    } catch (e) {
      setState({ error: String(e) });
    }
  }

  return (
    <div className="flex items-center gap-3">
      {state?.done && (
        <span className="flex items-center gap-1.5 text-xs text-[var(--color-ink-2)]">
          <CheckCircle2 size={14} color="var(--color-good)" /> {state.done}
        </span>
      )}
      {state?.error && (
        <span className="max-w-xs truncate text-xs" style={{ color: "var(--color-critical)" }} title={state.error}>
          {state.error}
        </span>
      )}
      <button
        onClick={click}
        disabled={state?.busy}
        className="flex items-center gap-2 rounded-lg px-3 py-2 text-sm text-[var(--color-ink-2)] hover:bg-[var(--color-raised)] hover:text-[var(--color-ink)] disabled:opacity-50"
      >
        {state?.busy ? <Loader2 size={15} className="animate-spin" /> : <Download size={15} />} {label}
      </button>
    </div>
  );
}
