import { useEffect } from "react";
import { Sparkles, X } from "lucide-react";

/** "**bold** rest" -> React nodes (the changelog uses only bold). */
function inline(text) {
  return text.split(/(\*\*[^*]+\*\*)/g).map((part, i) =>
    part.startsWith("**") && part.endsWith("**") ? (
      <strong key={i} className="font-semibold text-[var(--color-ink)]">
        {part.slice(2, -2)}
      </strong>
    ) : (
      part
    ),
  );
}

/** Bullets ("- ...") and paragraphs from a changelog section. */
function Notes({ text }) {
  const blocks = [];
  for (const line of text.split("\n")) {
    const t = line.trim();
    if (!t) continue;
    if (t.startsWith("- ")) {
      const last = blocks[blocks.length - 1];
      if (last?.type === "list") last.items.push(t.slice(2));
      else blocks.push({ type: "list", items: [t.slice(2)] });
    } else {
      blocks.push({ type: "p", text: t });
    }
  }
  return blocks.map((b, i) =>
    b.type === "list" ? (
      <ul key={i} className="flex flex-col gap-3">
        {b.items.map((item, j) => (
          <li key={j} className="flex gap-3 text-sm leading-relaxed text-[var(--color-ink-2)]">
            <span className="mt-2 h-1.5 w-1.5 shrink-0 rounded-full bg-[var(--color-accent)]" />
            <span>{inline(item)}</span>
          </li>
        ))}
      </ul>
    ) : (
      <p key={i} className="text-sm text-[var(--color-ink-2)]">
        {inline(b.text)}
      </p>
    ),
  );
}

export default function WhatsNew({ whatsNew, onClose, afterUpdate = true, subtitle }) {
  useEffect(() => {
    const onKey = (e) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return (
    <div
      className="fixed inset-0 z-50 grid place-items-center bg-black/60 backdrop-blur-sm"
      onMouseDown={(e) => e.target === e.currentTarget && onClose()}
    >
      <div className="card flex max-h-[85vh] w-full max-w-xl flex-col shadow-2xl" role="dialog" aria-modal="true">
        <div className="flex items-center gap-4 border-b border-[var(--color-hairline)] px-6 py-5">
          <div className="grid h-11 w-11 shrink-0 place-items-center rounded-xl bg-gradient-to-br from-[#3b9cff] to-[#9a80fb] shadow-lg">
            <Sparkles size={20} color="white" />
          </div>
          <div className="min-w-0 flex-1">
            <h2 className="text-base font-semibold">What's new in {whatsNew.version}</h2>
            <p className="text-xs text-[var(--color-ink-3)]">
              {subtitle ??
                (afterUpdate ? "SessionScope updated itself. Your sessions and settings are kept." : "The changes in this version.")}
            </p>
          </div>
          <button
            onClick={onClose}
            title="Close"
            className="rounded-md p-1.5 text-[var(--color-ink-3)] hover:bg-[var(--color-raised)] hover:text-[var(--color-ink)]"
          >
            <X size={16} />
          </button>
        </div>
        <div className="flex flex-col gap-4 overflow-y-auto px-6 py-5">
          <Notes text={whatsNew.notes} />
        </div>
        <div className="flex justify-end border-t border-[var(--color-hairline)] px-6 py-4">
          <button
            onClick={onClose}
            className="rounded-lg bg-[var(--color-accent)] px-4 py-2 text-sm font-medium text-white hover:brightness-110"
          >
            Got it
          </button>
        </div>
      </div>
    </div>
  );
}
