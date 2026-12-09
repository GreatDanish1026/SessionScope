import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";

import App from "./App.jsx";
import OverlayApp from "./overlay/OverlayApp.jsx";
import "./styles.css";

// One bundle, two windows: the main app and the in-game overlay.
const isOverlay = getCurrentWindow().label === "overlay";

ReactDOM.createRoot(document.getElementById("root")).render(
  <React.StrictMode>{isOverlay ? <OverlayApp /> : <App />}</React.StrictMode>,
);
