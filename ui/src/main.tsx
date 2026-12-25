import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { TrayMenuView } from "./components/TrayMenuView";
import "./styles.css";

const isTrayView = new URLSearchParams(window.location.search).get("view") === "tray";
if (isTrayView) {
  document.documentElement.classList.add("tray-mode");
  document.body.classList.add("tray-mode");
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    {isTrayView ? <TrayMenuView /> : <App />}
  </StrictMode>
);
