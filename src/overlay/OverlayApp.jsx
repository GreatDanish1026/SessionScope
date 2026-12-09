import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import { onEvent } from "../services/app";
import OverlayPanel from "./OverlayPanel";

/** Root of the overlay window: transparent page, data pushed by the core. */
export default function OverlayApp() {
  const [data, setData] = useState(null);
  const panel = useRef(null);
  const lastSize = useRef("");

  useEffect(() => {
    for (const el of [document.documentElement, document.body, document.getElementById("root")]) {
      el.style.background = "transparent";
      el.style.height = "auto";
      el.style.overflow = "hidden";
    }
    return onEvent("overlay-data", setData);
  }, []);

  // Tell the core how big the content is so the window fits it exactly.
  useEffect(() => {
    if (!panel.current) return;
    const report = () => {
      const r = panel.current.getBoundingClientRect();
      const key = `${Math.ceil(r.width)}x${Math.ceil(r.height)}`;
      if (key !== lastSize.current && r.width > 0) {
        lastSize.current = key;
        invoke("overlay_content_size", { width: Math.ceil(r.width), height: Math.ceil(r.height) }).catch(() => {});
      }
    };
    const observer = new ResizeObserver(report);
    observer.observe(panel.current);
    report();
    return () => observer.disconnect();
  }, [data !== null]);

  if (!data) return null;
  return <OverlayPanel data={data} panelRef={panel} />;
}
