import type { Bindings } from "./workspace-lab/shortcuts";

export interface ServerConfig {
  id_server: string;
  relay_server: string;
  key: string;
}

export interface TrustedClient {
  client_id: string;
  name: string;
  public_key: string;
}

export interface HostConfig {
  enabled: boolean;
  host_id: string;
  host_uuid: string;
  host_sk_b64: string;
  allowed_ports: number[];
  fallback_password: string;
  trusted_clients: TrustedClient[];
  quickview_privacy_screen?: boolean;
  quickview_lock_on_disconnect?: boolean;
  quickview_virtual_display?: boolean;
}

export type RdpClient = "mstsc" | "quickrdp";

// Only the connect_device call can carry an RDP password.
export type RdpLaunch =
  | { client: "mstsc"; username: ""; domain: "" }
  | { client: "quickrdp"; username: string; domain: string; password?: string; clipboard?: boolean;
      remember_password?: boolean; use_saved_password?: boolean };

export type SavedRdpAccount = { username: string; domain: string };

export interface DeviceConfig {
  id: string;
  name: string;
  os: string;
  mode: string;
  peer_id: string;
  auth_mode: string;
  peer_pk_b64: string;
  password: string;
  remote_host: string;
  remote_port: number;
  local_port: number;
  force_relay: boolean;
  rdp_client?: RdpClient;
  rdp_username?: string;
  rdp_domain?: string;
  rdp_preset: string;
  rdp_width: number;
  rdp_height: number;
  rdp_fullscreen: boolean;
  custom_cmd: string;
  pinned: boolean;
  group: string;
  last_connected_ts: number;
}

export interface AppConfig {
  my_id: string;
  client_name: string;
  client_sk_b64: string;
  server: ServerConfig;
  rustdesk_exe_path: string;
  host: HostConfig;
  devices: DeviceConfig[];
  minimize_to_tray: boolean;
  auto_refresh_online: boolean;
  auto_check_update: boolean;
  update_mirror_mode: "auto" | "direct" | "custom" | string;
  update_mirror_url: string;
  hide_rdp_bar: boolean;
  rdp_audio_mode: number;
  rdp_redirect_clipboard: boolean;
  default_rdp_client?: RdpClient;
  rdp_keep_animations: boolean;
  workspace_shortcuts?: Bindings | null;
  theme: "system" | "light" | "dark" | string;
  groups: string[];
  window_width?: number;
  window_height?: number;
  window_maximized?: boolean;
}

export interface PairCodeInfo {
  code: string;
  token: string;
  remaining_secs: number;
}

export interface UpdateInfo {
  current_version: string;
  latest_version: string;
  has_update: boolean;
  release_name: string;
  release_notes: string;
  published_at: string;
  html_url: string;
  download_url: string;
  asset_name: string;
  asset_size: number;
  asset_sha256?: string;
}

export interface UpdateProgress {
  downloaded: number;
  total: number;
  percent: number;
  speed_bps?: number;
  stage: string;
}

export interface HostSessionInfo {
  session_id: number;
  client_name: string;
  port: number;
  started_ts: number;
}

export type TakeoverPrompt = SavedRdpAccount & { id: string; device: string };

export interface AppSnapshot {
  takeovers?: TakeoverPrompt[];
  config: AppConfig;
  online: Record<string, boolean>;
  statuses: Record<string, string>;
  connected: Record<string, boolean>;
  conn_states: Record<string, string>;
  modes: Record<string, string>;
  server_rtt_ms: number | null;
  refreshing_online: boolean;
  host_online: boolean;
  host_running: boolean;
  host_status: string;
  host_logs: string[];
  active_host_sessions: HostSessionInfo[];
  active_pair_code: PairCodeInfo | null;
  autostart_enabled: boolean;
  current_exe_path: string;
  autostart_path: string;
  autostart_path_mismatch: boolean;
  last_update_error: string | null;
  host_service_installed: boolean;
  host_service_running?: boolean;
  virtual_display_driver_installed: boolean;
  rdp_gpu_enabled: boolean;
  rdp_60fps_enabled: boolean;
  rdp_disconnect_guard_enabled: boolean;
  app_version: string;
  latest_update: UpdateInfo | null;
  update_checking: boolean;
}

export interface RefreshResult {
  online_count: number;
  total_count: number;
  rtt_ms: number;
}

export interface ToastMessage {
  id: number;
  kind: "info" | "success" | "warn" | "error";
  message: string;
}

export type NavTab = "devices" | "host" | "settings";
