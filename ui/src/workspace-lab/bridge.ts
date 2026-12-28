import { invoke } from "@tauri-apps/api/core";
import { useCallback, useLayoutEffect, useRef, useState } from "react";
import type { Bindings } from "./shortcuts";

export interface WorkspaceTab {
  /** 后端稳定的标签 ID，排序、设备重名和跨窗拖动都不改变它。 */
  index: number;
  title: string;
  device: string;
  screen: number;
  start: boolean;
  closable: boolean;
  offline?: boolean;
  quickView?: boolean;
  isMac?: boolean;
  cursorStyle?: number;
  privacyScreen?: boolean;
  bitrateKbps?: number;
}

export interface Transfer {
  id: string;
  direction: "up" | "down";
  done: number;
  total: number | null;
  files: number;
  cancelling: boolean;
  status: "running" | "finished" | "cancelled" | "failed" | "stopped";
}

export interface QuickViewStats {
  route: string;
  width: number;
  height: number;
  fps: number;
  lag_ms: number;
  rx_bytes: number;
  tx_bytes: number;
  rx_bps: number;
  gaps: number;
  path: string;
  clip_state?: string;
  clip_received?: number;
  clip_total?: number;
}

interface Progress { index: number; transfers: Transfer[] }
interface StatsEvent { index: number; stats: QuickViewStats }

export interface WorkspaceState {
  transfers: Transfer[];
  stats?: QuickViewStats | null;
  dark: boolean;
  fullscreen: boolean;
  bar: boolean;
  barFraction: number;
  device: string;
  tabs: WorkspaceTab[];
  active: number;
  dragging: number | null;
  dropSlot: number | null;
  layout: string;
  busy: boolean;
  retry: [number, number] | null;
  error: string | null;
  bindings: Bindings;
  overlay: "none" | "menu" | "settings";
}

type Action = "cancelTransfer" | "ready" | "cancelRetry" | "new" | "devices" | "closeTab" | "select" | "capture" | "drop" | "detach" | "drag" | "menu" | "settings"
  | "apply" | "dismiss" | "minimize" | "maximize" | "fullscreen" | "close" | "disconnect"
  | "macCursor" | "sendSas" | "togglePrivacy" | "setBitrate" | "shortcut";

export type Command = (action: Action, data?: Record<string, number | string>) => void;
export interface Props { state: WorkspaceState; send: Command }

export function useWorkspace() {
  const [state, update] = useState<WorkspaceState>();
  const [failed, setFailed] = useState(false);
  const revision = useRef(0);
  const latest = useRef<Progress>();
  const latestStats = useRef<StatsEvent>();
  const send = useCallback<Command>((action, data = {}) => {
    const seq = ++revision.current;
    const before = latest.current;
    const beforeStats = latestStats.current;
    void invoke<WorkspaceState | null>("workspace_lab", { action, data }).then(next => {
      if (seq !== revision.current || !next) return;
      // 取消响应可能落后于终态事件，不能让旧快照把「已取消」改回「传输中」。
      const progress = latest.current;
      const statsEv = latestStats.current;
      let merged = progress && progress !== before && progress.index === next.active && !next.retry
        ? { ...next, transfers: progress.transfers } : next;
      if (statsEv && statsEv !== beforeStats && statsEv.index === next.active && !next.retry) {
        merged = { ...merged, stats: statsEv.stats };
      }
      update(merged);
      setFailed(false);
    }).catch(() => { if (seq === revision.current) setFailed(true); });
  }, []);

  useLayoutEffect(() => {
    function receive(event: Event) {
      ++revision.current;
      update((event as CustomEvent<WorkspaceState>).detail);
      setFailed(false);
    }
    // 进度只属于当前活动会话，不能覆盖切换标签或拖动的命令响应。
    function progress(event: Event) {
      latest.current = (event as CustomEvent<Progress>).detail;
      const { index, transfers } = latest.current;
      update(prev => prev?.active === index ? { ...prev, transfers } : prev);
    }
    function onStats(event: Event) {
      latestStats.current = (event as CustomEvent<StatsEvent>).detail;
      const { index, stats } = latestStats.current;
      update(prev => prev?.active === index ? { ...prev, stats } : prev);
    }
    window.addEventListener("quickdesk-transfers", progress);
    window.addEventListener("quickdesk-stats", onStats);
    window.addEventListener("quickdesk-lab", receive);
    send("ready");
    return () => {
      window.removeEventListener("quickdesk-transfers", progress);
      window.removeEventListener("quickdesk-stats", onStats);
      window.removeEventListener("quickdesk-lab", receive);
    };
  }, [send]);

  useLayoutEffect(() => {
    if (state) document.documentElement.dataset.theme = state.dark ? "dark" : "light";
  }, [state?.dark]);
  return { state, failed, send };
}

// Native pixels bypass the DOM. Notify the host whenever the overlay changes its footprint.
export function useCutout(overlay?: WorkspaceState["overlay"], index?: number) {
  useLayoutEffect(() => {
    if (!overlay || overlay === "none") return;
    const panel = document.querySelector<HTMLElement>("[data-lab-overlay]");
    if (!panel) return;
    let last = "";
    const measure = () => {
      if (document.hidden || !panel.isConnected) return;
      const rect = panel.getBoundingClientRect();
      const x = Math.floor(rect.left), y = Math.floor(rect.top);
      const data = { x, y, width: Math.ceil(rect.right) - x, height: Math.ceil(rect.bottom) - y };
      const signature = JSON.stringify(data) + window.devicePixelRatio;
      if (signature === last) return;
      last = signature;
      void invoke("workspace_lab", { action: "cutout", data: { ...data, index } }).catch(() => { last = ""; });
    };
    const observer = new ResizeObserver(measure);
    observer.observe(panel);
    window.addEventListener("resize", measure);
    document.addEventListener("visibilitychange", measure);
    measure();
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", measure);
      document.removeEventListener("visibilitychange", measure);
    };
  }, [overlay, index]);
}
