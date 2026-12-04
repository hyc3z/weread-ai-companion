import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import "./index.css";
import { OverlayApp } from "./windows/OverlayApp";
import { PopoverApp } from "./windows/PopoverApp";

function resolveWindowView(): "overlay" | "popover" {
  if (window.location.hash.includes("overlay")) {
    return "overlay";
  }
  try {
    const label = getCurrentWebviewWindow().label;
    if (label === "overlay") return "overlay";
  } catch {
    // Fallback outside Tauri webview (e.g. browser dev preview)
  }
  return "popover";
}

const view = resolveWindowView();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {view === "overlay" ? <OverlayApp /> : <PopoverApp />}
  </React.StrictMode>,
);
