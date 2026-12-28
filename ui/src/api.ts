import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AppSnapshot,
  DeviceConfig,
  PairCodeInfo,
  RdpLaunch,
  SavedRdpAccount,
  RefreshResult,
  ServerConfig,
  UpdateInfo,
  UpdateProgress,
} from "./types";

// Native startup injects the same profile into the main window and the tray.
export const isDevInstance =
  (window as Window & { __QUICKDESK_DEV__?: boolean }).__QUICKDESK_DEV__ === true;
export const supportsQuickView =
  (window as Window & { __QUICKDESK_QUICKVIEW__?: boolean }).__QUICKDESK_QUICKVIEW__ === true;

export const supportsRememberRdp =
  (window as Window & { __QUICKDESK_REMEMBER_RDP__?: boolean }).__QUICKDESK_REMEMBER_RDP__ === true;
export const supportsWorkspaceShortcuts =
  (window as Window & { __QUICKDESK_WORKSPACE_SHORTCUTS__?: boolean }).__QUICKDESK_WORKSPACE_SHORTCUTS__ === true;

export const api = {
  getState: () => invoke<AppSnapshot>("get_state"),
  refreshOnline: () => invoke<RefreshResult>("refresh_online"),
  connectDevice: (devId: string, rdp?: RdpLaunch) =>
    invoke<void>("connect_device", rdp ? { devId, rdp } : { devId }),
  answerTakeover: (id: string, rdp?: RdpLaunch) => invoke<void>("answer_takeover", { id, rdp }),
  joinSession: (devId: string) => invoke<void>("connect_device", { devId, join: true }),
  savedRdpAccount: (devId: string) =>
    invoke<SavedRdpAccount | null>("saved_rdp_account", { devId }),
  forgetRdpPassword: (devId: string) => invoke<void>("forget_rdp_password", { devId }),
  disconnectDevice: (devId: string) => invoke<void>("disconnect_device", { devId }),
  focusRemoteTab: (devId: string) => invoke<void>("focus_remote_tab", { devId }),
  showDisplaySettings: (devId: string) => invoke<void>("show_display_settings", { devId }),
  onWorkspaceDevices: (cb: () => void) => listen("workspace-devices", cb),
  setDevicePreset: (
    devId: string,
    preset: string,
    width?: number,
    height?: number,
    fullscreen?: boolean
  ) => invoke<void>("set_device_preset", { devId, preset, width, height, fullscreen }),
  toggleDevicePin: (devId: string) => invoke<boolean>("toggle_device_pin", { devId }),
  saveDevice: (device: DeviceConfig) => invoke<void>("save_device", { device }),
  deleteDevice: (devId: string) => invoke<void>("delete_device", { devId }),
  pairDevice: (params: {
    tokenOrId: string;
    code: string;
    alias: string;
    group: string;
    mode: string;
    forceRelay: boolean;
  }) => invoke<string>("pair_device", params),
  startHost: () => invoke<void>("start_host"),
  stopHost: () => invoke<void>("stop_host"),
  generatePairCode: () => invoke<PairCodeInfo>("generate_pair_code"),
  removeTrustedClient: (publicKey: string) =>
    invoke<void>("remove_trusted_client", { publicKey }),
  installHostAutostart: (install: boolean) =>
    invoke<string>("install_host_autostart", { install }),
  installVirtualDisplayDriver: () => invoke<string>("install_virtual_display_driver"),
  setHostPrivacyOptions: (params: {
    privacyScreen?: boolean;
    lockOnDisconnect?: boolean;
    virtualDisplay?: boolean;
  }) => invoke<string>("set_host_privacy_options", params),
  setRdpGpu: (enabled: boolean) => invoke<string>("set_rdp_gpu", { enabled }),
  setRdpDisconnectGuard: (enabled: boolean) =>
    invoke<string>("set_rdp_disconnect_guard", { enabled }),
  setRdp60Fps: (enabled: boolean) => invoke<string>("set_rdp_60fps", { enabled }),
  parseRustdeskConfig: (encoded: string) =>
    invoke<ServerConfig>("parse_rustdesk_config", { encoded }),
  importLocalRustdesk: () => invoke<ServerConfig>("import_local_rustdesk"),
  saveServerSettings: (server: ServerConfig, rustdeskExePath: string) =>
    invoke<void>("save_server_settings", { server, rustdeskExePath }),
  updateGeneralSettings: (params: {
    minimizeToTray: boolean;
    autoRefreshOnline: boolean;
    autoCheckUpdate: boolean;
    hideRdpBar: boolean;
    rdpAudioMode: number;
    rdpRedirectClipboard: boolean;
    theme: string;
    autostart: boolean;
  }) => invoke<void>("update_general_settings", params),
  setDefaultRdpClient: (client: import("./types").RdpClient | null) =>
    invoke<void>("set_default_rdp_client", { client }),
  setRdpKeepAnimations: (enabled: boolean) =>
    invoke<void>("set_rdp_keep_animations", { enabled }),
  setWorkspaceShortcuts: (raw: string) =>
    invoke<void>("set_workspace_shortcuts", { raw }),
  syncAutostartPath: () => invoke<void>("sync_autostart_path"),
  openInstallDir: () => invoke<void>("open_install_dir"),
  addGroup: (name: string) => invoke<void>("add_group", { name }),
  renameGroup: (oldName: string, newName: string) =>
    invoke<void>("rename_group", { oldName, newName }),
  deleteGroup: (name: string) => invoke<void>("delete_group", { name }),
  readClipboard: () => invoke<string>("read_clipboard"),
  showMainWindow: () => invoke<void>("show_main_window"),
  hideTrayMenu: () => invoke<void>("hide_tray_menu"),
  checkUpdate: () => invoke<UpdateInfo>("check_update"),
  installUpdate: () => invoke<void>("install_update"),
  saveUpdateMirror: (mode: string, customUrl: string) =>
    invoke<void>("save_update_mirror", { mode, customUrl }),
  openUrl: (url: string) => invoke<void>("open_url", { url }),
  mainWindowReady: () => invoke<void>("main_window_ready"),
  quitApp: () => invoke<void>("quit_app"),
  onStateChanged: (cb: (snap: AppSnapshot) => void): Promise<UnlistenFn> =>
    listen<AppSnapshot>("state-changed", (e) => cb(e.payload)),
  onUpdateProgress: (cb: (progress: UpdateProgress) => void): Promise<UnlistenFn> =>
    listen<UpdateProgress>("update-progress", (e) => cb(e.payload)),
  onToast: (
    cb: (toast: { kind: "info" | "success" | "warn" | "error"; message: string }) => void
  ): Promise<UnlistenFn> =>
    listen<{ kind: "info" | "success" | "warn" | "error"; message: string }>(
      "toast",
      (e) => cb(e.payload)
    ),
};

export function resolveEffectiveTheme(mode?: string): "dark" | "light" {
  if (mode === "dark") return "dark";
  if (mode === "light") return "light";
  if (typeof window !== "undefined" && window.matchMedia) {
    return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }
  return "light";
}

export function formatReleaseNotes(raw: string, fallback: string): string {
  const cleaned = raw.replace(/\*\*/g, "").trim();
  return cleaned || fallback;
}

export function maskId(id: string): string {
  if (id.length <= 4) return id;
  return `${id.slice(0, 3)}···${id.slice(-3)}`;
}

export function modeLabel(mode: string): string {
  switch (mode) {
    case "rdp":
      return "RDP";
    case "quickview":
      return "QuickView";
    case "vnc":
      return "VNC";
    case "rustdesk":
      return "RustDesk";
    case "ssh":
      return "SSH";
    default:
      return "TCP";
  }
}

export function presetLabel(devOrPreset: string | DeviceConfig): string {
  const preset = typeof devOrPreset === "string" ? devOrPreset : devOrPreset.rdp_preset;
  switch (preset) {
    case "fullscreen_auto":
      return "自适应";
    case "multimon":
      return "多屏";
    case "dual_1080p_window":
      return "双屏 1080P";
    case "dual_2k_window":
      return "双屏 2K";
    case "4k_fullscreen":
      return "4K";
    case "2k_fullscreen":
    case "2k_window":
      return "2K";
    case "1080p_fullscreen":
    case "1080p_window":
      return "1080P";
    case "custom": {
      if (typeof devOrPreset !== "string" && devOrPreset.rdp_width >= 640 && devOrPreset.rdp_height >= 480) {
        return `${devOrPreset.rdp_width}×${devOrPreset.rdp_height}`;
      }
      return "自定义";
    }
    default:
      return "2K";
  }
}
