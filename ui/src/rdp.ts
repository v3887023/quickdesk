import { api, modeLabel } from "./api";
import type { AppSnapshot, DeviceConfig, RdpClient } from "./types";

export function isLan(dev: DeviceConfig) {
  return dev.auth_mode === "lan" && (dev.mode === "rdp" || dev.mode === "quickview");
}

// QuickView 在对照模式下仍用独立窗口，只有嵌入工作区的连接可以返回标签页。
export function workspaceMode(mode?: string) {
  if (mode === "LAN · QuickView · Tab") return "quickview";
  if (mode?.endsWith(" · QuickRDP")) return "rdp";
}

export function clientOf(dev: DeviceConfig): RdpClient {
  return dev.rdp_client === "quickrdp" ? "quickrdp" : "mstsc";
}

export function clientLabel(dev: DeviceConfig) {
  if (dev.mode !== "rdp") return modeLabel(dev.mode);
  return clientOf(dev) === "quickrdp" ? "QuickRDP" : "系统 RDP";
}

export function isOnline(dev: DeviceConfig, snap: AppSnapshot) {
  if (!isLan(dev)) return snap.online[dev.peer_id];
  // mstsc only reports process launch. LAN has no presence heartbeat.
  return !!snap.connected[dev.id] && !snap.modes[dev.id]?.includes("mstsc");
}

export function validLanAddress(value: string) {
  const octets = value.trim().split(".");
  if (octets.length !== 4 || !octets.every(s => /^(0|[1-9]\d{0,2})$/.test(s) && Number(s) < 256))
    return false;
  const [a, b] = octets.map(Number);
  return a === 10 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168);
}

export const multimonNotice = "「多屏全屏」使用 mstsc 的本地显示器布局。用 QuickRDP 时请选择双屏标签或单屏分辨率。";

export const dualPresets = [
  { key: "dual_1080p_window", title: "双屏 1080P", sub: "每屏 1920×1080" },
  { key: "dual_2k_window", title: "双屏 2K", sub: "每屏 2560×1440" },
] as const;

export function isDual(preset: string) {
  return dualPresets.some(p => p.key === preset);
}

// The tray is a separate WebView. Only send the device ID, never login details.
// If the main window was destroyed, wait for its React listener to announce itself.
const trayChannel = "quickdesk:rdp-login";
export async function requestTrayLogin(id: string) {
  if (typeof BroadcastChannel === "undefined") return api.showMainWindow();
  const channel = new BroadcastChannel(trayChannel);
  const request = () => channel.postMessage({ action: "login", id });
  const timer = window.setTimeout(() => channel.close(), 10000);
  channel.onmessage = ({ data }) => {
    if (data?.action === "ready") request();
    if (data?.action === "received" && data.id === id) {
      window.clearTimeout(timer);
      channel.close();
    }
  };
  request();
  await api.showMainWindow();
}

export function listenForTrayLogin(onLogin: (id: string) => void) {
  if (typeof BroadcastChannel === "undefined") return;
  const channel = new BroadcastChannel(trayChannel);
  channel.onmessage = ({ data }) => {
    if (data?.action !== "login" || typeof data.id !== "string") return;
    channel.postMessage({ action: "received", id: data.id });
    onLogin(data.id);
  };
  channel.postMessage({ action: "ready" });
  return () => channel.close();
}
