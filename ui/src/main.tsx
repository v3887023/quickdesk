import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { TrayMenuView } from "./components/TrayMenuView";
import "./styles.css";

import { resolveEffectiveTheme } from "./api";
import type { AppSnapshot } from "./types";

const initSnap = (window as unknown as { __QUICKDESK_INIT__?: AppSnapshot }).__QUICKDESK_INIT__;
document.documentElement.setAttribute(
  "data-theme",
  resolveEffectiveTheme(initSnap?.config?.theme)
);

const view = new URLSearchParams(window.location.search).get("view");
const isTrayView = view === "tray";
if (isTrayView) {
  document.documentElement.classList.add("tray-mode");
  document.body.classList.add("tray-mode");
}

window.addEventListener("contextmenu", (e) => {
  const target = e.target as HTMLElement | null;
  if (!target?.closest("input, textarea, [contenteditable='true']")) {
    e.preventDefault();
  }
});

const root = createRoot(document.getElementById("root")!);
if (view === "tauri-workspace") {
  void import("./workspace-lab/Workspace").then(({ Workspace }) => root.render(<Workspace />));
} else {
  root.render(<StrictMode>{isTrayView ? <TrayMenuView /> : <App />}</StrictMode>);
}
