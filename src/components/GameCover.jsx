import { useState } from "react";
import { convertFileSrc } from "@tauri-apps/api/core";

import { storeInfo } from "./StoreBadge";

/** Local art file → URL the WebView may load (asset protocol), cache-busted. */
export function artUrl(path, version) {
  if (!path) return null;
  return `${convertFileSrc(path)}${version ? `?v=${version}` : ""}`;
}

/** Up to two initials: "Resident Evil 4" → "RE". */
function initials(name) {
  const words = name
    .replace(/[™®©:]/g, " ")
    .split(/\s+/)
    .filter((w) => /^[A-Za-z]/.test(w));
  return (words.length > 1 ? words[0][0] + words[1][0] : (words[0] ?? name).slice(0, 2)).toUpperCase();
}

/** Generated tile for games without art: store colour, initials, name. */
function FallbackCover({ game }) {
  const { color } = storeInfo(game.store);
  return (
    <div
      className="flex h-full w-full flex-col justify-between p-[9cqw] @max-[7rem]:items-center @max-[7rem]:justify-center"
      style={{
        background: `radial-gradient(120% 80% at 0% 0%, color-mix(in oklab, ${color} 45%, transparent), transparent 70%),
          linear-gradient(160deg, var(--color-raised), var(--color-panel))`,
      }}
    >
      <span className="text-[clamp(0.75rem,26cqw,2.25rem)] font-semibold leading-none tracking-tight text-white/90">
        {initials(game.name)}
      </span>
      <span className="line-clamp-3 text-sm font-semibold leading-snug text-white/85 @max-[7rem]:hidden">{game.name}</span>
    </div>
  );
}

/** Portrait cover (2:3) with a generated tile when there is no art. */
export default function GameCover({ game, className = "" }) {
  const [failed, setFailed] = useState(false);
  const src = artUrl(game.coverPath, game.artVersion);
  return (
    <div className={`@container relative aspect-[2/3] overflow-hidden rounded-xl bg-[var(--color-raised)] ${className}`}>
      {src && !failed ? (
        <img
          src={src}
          alt=""
          loading="lazy"
          draggable={false}
          onError={() => setFailed(true)}
          className="h-full w-full object-cover"
        />
      ) : (
        <FallbackCover game={game} />
      )}
    </div>
  );
}
