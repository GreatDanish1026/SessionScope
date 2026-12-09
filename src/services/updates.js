// Updates come from the GitHub releases' latest.json (signed installers),
// checked by Tauri's updater plugin.
import { useCallback, useEffect, useState } from "react";
import { check } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";

const FIRST_CHECK_MS = 20_000;
const CHECK_EVERY_MS = 6 * 60 * 60 * 1000;

/**
 * Shared update state: { update, checking, lastError, checkedAt, checkNow }.
 * `update` is the plugin's Update object when a newer version exists.
 */
export function useUpdates() {
  const [state, setState] = useState({ update: null, checking: false, lastError: null, checkedAt: null, failed: false });

  const checkNow = useCallback(async (quiet = false) => {
    setState((s) => ({ ...s, checking: true, lastError: null }));
    try {
      const update = await check();
      setState({ update: update ?? null, checking: false, lastError: null, checkedAt: Date.now(), failed: false });
      return update ?? null;
    } catch (e) {
      // A quiet background check stays quiet (offline, no release yet).
      const text = /release JSON/i.test(String(e)) ? "GitHub has no release information right now, or this PC is offline." : String(e);
      setState((s) => ({ ...s, checking: false, lastError: quiet ? null : text, failed: true }));
      return null;
    }
  }, []);

  useEffect(() => {
    const first = setTimeout(() => checkNow(true), FIRST_CHECK_MS);
    const every = setInterval(() => checkNow(true), CHECK_EVERY_MS);
    return () => {
      clearTimeout(first);
      clearInterval(every);
    };
  }, [checkNow]);

  return { ...state, checkNow };
}

/** Downloads and runs the installer, then restarts. onProgress(0..1 or null). */
export async function installUpdate(update, onProgress) {
  let total = 0;
  let done = 0;
  await update.downloadAndInstall((event) => {
    if (event.event === "Started") total = event.data.contentLength ?? 0;
    if (event.event === "Progress") {
      done += event.data.chunkLength;
      onProgress(total ? done / total : null);
    }
    if (event.event === "Finished") onProgress(1);
  });
  await relaunch();
}
