import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ArrowUpCircle, Download, Minus, Monitor, Radio, Settings, Square, X } from "lucide-react";
import { api, formatReleaseNotes, isDevInstance, resolveEffectiveTheme } from "./api";
import { DevicesView } from "./components/DevicesView";
import { HostView } from "./components/HostView";
import {
  DeleteConfirmModal,
  DeviceModal,
  ManageGroupsModal,
  RdpLoginModal,
  UpdateModal,
} from "./components/Modals";
import { SettingsView, type SettingsSection } from "./components/SettingsView";
import { clientOf, isLan, listenForTrayLogin, multimonNotice, workspaceMode } from "./rdp";
import type { AppSnapshot, DeviceConfig, NavTab, RdpLaunch, ToastMessage } from "./types";

export function App() {
  const [snap, setSnap] = useState<AppSnapshot | null>(
    () => (window as unknown as { __QUICKDESK_INIT__?: AppSnapshot }).__QUICKDESK_INIT__ ?? null
  );
  const [tab, setTab] = useState<NavTab>("devices");
  const [settingsSection, setSettingsSection] = useState<SettingsSection>("general");
  const [settingsJumpSeq, setSettingsJumpSeq] = useState(0);
  const openSettingsSection = useCallback((sec: SettingsSection) => {
    setSettingsSection(sec);
    setSettingsJumpSeq((n) => n + 1);
    setTab("settings");
  }, []);
  const [selectedGroup, setSelectedGroup] = useState<string | null>(null);
  const [searchQuery, setSearchQuery] = useState("");
  const [login, setLogin] = useState<DeviceConfig | null>(null);
  const [deviceModal, setDeviceModal] = useState<{ open: boolean; editing: DeviceConfig | null; lan?: boolean }>({
    open: false,
    editing: null,
  });
  const [deleteTarget, setDeleteTarget] = useState<DeviceConfig | null>(null);
  const [manageGroupsOpen, setManageGroupsOpen] = useState(false);
  const [updateModal, setUpdateModal] = useState<{ open: boolean; autoStart: boolean }>({
    open: false,
    autoStart: false,
  });
  const [dismissedUpdateVer, setDismissedUpdateVer] = useState<string | null>(null);
  const [toasts, setToasts] = useState<ToastMessage[]>([]);
  const toastSeq = useRef(0);
  const searchRef = useRef<HTMLInputElement | null>(null);

  const pushToast = useCallback(
    (kind: "info" | "success" | "warn" | "error", message: string) => {
      const id = ++toastSeq.current;
      setToasts((prev) => [...prev.slice(-2), { id, kind, message }]);
      window.setTimeout(() => {
        setToasts((prev) => prev.filter((t) => t.id !== id));
      }, 3400);
    },
    []
  );

  useEffect(() => {
    const rafId = window.requestAnimationFrame(() => {
      api.mainWindowReady().catch(() => {});
    });
    api.getState().then(setSnap);
    let unState: (() => void) | undefined;
    let unToast: (() => void) | undefined;
    const pickDevice = api.onWorkspaceDevices(() => {
      setTab("devices");
      setSearchQuery("");
      setSelectedGroup(null);
      window.setTimeout(() => searchRef.current?.focus(), 20);
    });
    api.onStateChanged(setSnap).then((u) => {
      unState = u;
    });
    api.onToast((t) => pushToast(t.kind, t.message)).then((u) => {
      unToast = u;
    });
    return () => {
      unState?.();
      unToast?.();
      void pickDevice.then(unlisten => unlisten());
    };
  }, [pushToast]);

  const updateErrorShown = useRef(false);
  useEffect(() => {
    if (snap?.last_update_error && !updateErrorShown.current) {
      updateErrorShown.current = true;
      pushToast("error", "上次更新失败，请在设置的常规页查看原因");
    }
  }, [snap?.last_update_error, pushToast]);

  useEffect(() => {
    const mode = snap?.config.theme;
    const apply = () => {
      document.documentElement.setAttribute("data-theme", resolveEffectiveTheme(mode));
    };
    apply();
    if (mode !== "dark" && mode !== "light" && window.matchMedia) {
      const mql = window.matchMedia("(prefers-color-scheme: dark)");
      mql.addEventListener("change", apply);
      return () => mql.removeEventListener("change", apply);
    }
  }, [snap?.config.theme]);

  useEffect(() => {
    if (!snap?.active_pair_code) return;
    const t = window.setInterval(() => {
      api.getState().then(setSnap);
    }, 1000);
    return () => window.clearInterval(t);
  }, [Boolean(snap?.active_pair_code)]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setTab("devices");
        window.setTimeout(() => searchRef.current?.focus(), 20);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const handleRefresh = async () => {
    if (snap?.config.devices.length && snap.config.devices.every(isLan)) {
      pushToast("info", "局域网设备可直接连接，无需查询服务器状态");
      return;
    }
    try {
      const res = await api.refreshOnline();
      pushToast("success", `已同步状态（${res.online_count} 台在线 · ${res.rtt_ms}ms）`);
    } catch (e) {
      const msg = String(e);
      if (msg !== "正在刷新中") {
        pushToast("warn", `状态同步失败: ${msg}`);
      }
    }
  };

  const connect = useCallback((device: DeviceConfig, client = clientOf(device)) => {
    if (device.mode === "rdp" && client === "quickrdp") {
      if (device.rdp_preset === "multimon") {
        pushToast("warn", multimonNotice);
        return;
      }
      setLogin(device);
      return;
    }
    const override: RdpLaunch | undefined = device.mode === "rdp" && client !== clientOf(device)
      ? { client: "mstsc", username: "", domain: "" }
      : undefined;
    api.connectDevice(device.id, override).catch(() => pushToast("error", "无法发起连接，请检查设备配置"));
  }, [pushToast]);

  useEffect(() => {
    if (!snap) return;
    return listenForTrayLogin((id) => {
      const d = snap.config.devices.find(item => item.id === id);
      if (!d || d.mode !== "rdp" || clientOf(d) !== "quickrdp" ||
          snap.connected[id] || snap.conn_states[id] === "connecting") return;
      setTab("devices");
      connect(d, "quickrdp");
    });
  }, [snap, connect]);

  if (!snap) {
    return (
      <div
        style={{
          height: "100vh",
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          color: "var(--text-muted)",
        }}
      >
        正在加载 {isDevInstance ? "QuickDesk Dev" : "QuickDesk"}...
      </div>
    );
  }

  const takeover = snap.takeovers?.[0];
  const sharedDevice = takeover && snap.config.devices.find(d => d.id === takeover.device);
  const win = getCurrentWindow();
  const groupCountsMap = new Map<string, number>();
  for (const g of snap.config.groups ?? []) {
    const t = g.trim();
    if (t) groupCountsMap.set(t, 0);
  }
  for (const d of snap.config.devices) {
    const g = d.group.trim();
    if (g) groupCountsMap.set(g, (groupCountsMap.get(g) ?? 0) + 1);
  }
  const groupEntries = Array.from(groupCountsMap.entries()).sort((a, b) =>
    a[0].localeCompare(b[0])
  );
  const existingGroups = groupEntries.map(([g]) => g);
  const hasServer = Boolean(snap.config.server.id_server.trim());
  const rtt = snap.server_rtt_ms;
  const lanCount = snap.config.devices.filter(isLan).length;
  const totalCount = snap.config.devices.length - lanCount;
  const onlineCount = snap.config.devices.filter((d) => !isLan(d) && snap.online[d.peer_id]).length;
  const connCount = Object.values(snap.connected).filter(Boolean).length;
  const controllerNames = Array.from(
    new Set((snap.active_host_sessions ?? []).map((s) => s.client_name).filter(Boolean))
  );
  const isControlled = controllerNames.length > 0;

  return (
    <div className="app-shell">
      {/* Unified Frameless Top Navigation Bar */}
      <header className="topbar" data-tauri-drag-region>
        <div className="topbar-left" data-tauri-drag-region>
          {isDevInstance && (
            <span className="dev-brand" data-tauri-drag-region>
              QuickDesk <span className="dev-badge">DEV</span>
            </span>
          )}
          <nav className="top-nav">
            <button
              className={`top-nav-btn ${tab === "devices" ? "active" : ""}`}
              onClick={() => setTab("devices")}
            >
              <Monitor size={14} strokeWidth={1.8} />
              <span>我的设备</span>
            </button>
            {!isDevInstance && (
              <button
                className={`top-nav-btn ${tab === "host" ? "active" : ""}`}
                onClick={() => setTab("host")}
              >
                <Radio size={14} strokeWidth={1.8} />
                <span>本机被控</span>
                {(isControlled || snap.host_online) && (
                  <span
                    className="nav-live-dot"
                    style={isControlled ? { background: "#6366f1" } : undefined}
                  />
                )}
              </button>
            )}
            <button
              className={`top-nav-btn ${tab === "settings" ? "active" : ""}`}
              onClick={() => setTab("settings")}
            >
              <Settings size={14} strokeWidth={1.8} />
              <span>设置</span>
            </button>
          </nav>
        </div>

        <div className="topbar-right">
          <div className="win-controls">
            <button className="win-btn" title="最小化" onClick={() => win.minimize()}>
              <Minus size={15} />
            </button>
            <button className="win-btn" title="最大化 / 还原" onClick={() => win.toggleMaximize()}>
              <Square size={12} />
            </button>
            <button
              className="win-btn close"
              title={snap.config.minimize_to_tray ? "最小化到托盘" :
                Object.values(snap.modes).some(workspaceMode)
                  ? "最小化设备列表，保留远程标签页" : "关闭"}
              onClick={() => win.close()}
            >
              <X size={15} />
            </button>
          </div>
        </div>
      </header>

      <main className="page-scroll">
        <div className="page-container">
          {tab === "devices" && (
            <DevicesView
              snap={snap}
              selectedGroup={selectedGroup}
              onSelectGroup={setSelectedGroup}
              searchQuery={searchQuery}
              onSearchChange={setSearchQuery}
              searchInputRef={searchRef}
              onRefresh={handleRefresh}
              onAddDevice={() => setDeviceModal({ open: true, editing: null })}
              onAddLan={() => setDeviceModal({ open: true, editing: null, lan: true })}
              onConnect={connect}
              onEditDevice={(dev) => setDeviceModal({ open: true, editing: dev })}
              onAskDelete={setDeleteTarget}
              onOpenManageGroups={() => setManageGroupsOpen(true)}
              onOpenSettingsTab={() => openSettingsSection("server")}
              onToast={pushToast}
            />
          )}
          {!isDevInstance && tab === "host" && <HostView snap={snap} onToast={pushToast} />}
          {tab === "settings" && (
            <SettingsView
              snap={snap}
              section={settingsSection}
              scrollJumpSeq={settingsJumpSeq}
              onChangeSection={setSettingsSection}
              onToast={pushToast}
            />
          )}
        </div>
      </main>

      {/* Bottom Status Bar */}
      <footer className="statusbar">
        <div className="statusbar-left">
          <button
            type="button"
            className="statusbar-btn"
            title="前往服务器设置"
            onClick={() => openSettingsSection("server")}
          >
            <span
              className="nav-live-dot"
              style={{
                background: hasServer ? (rtt !== null ? "#22c55e" : "#3b82f6") : "#f59e0b",
              }}
            />
            <span>{hasServer ? snap.config.server.id_server : isDevInstance && snap.config.devices.some(d => d.id.startsWith("preview-")) ? "沿用原配对 · 连接时读取服务器" : "未配置服务器"}</span>
            {rtt !== null && <span className="mono">{rtt}ms</span>}
          </button>

          <span className="statusbar-sep" />

          {isDevInstance ? (
            <span style={{ color: "var(--text-secondary)" }}>独立配置 · 本机被控已禁用</span>
          ) : (
            <button
              type="button"
              className="statusbar-btn"
              title="前往本机被控"
              onClick={() => setTab("host")}
            >
              <span
                className="nav-live-dot"
                style={{
                  background: isControlled
                    ? "#6366f1"
                    : snap.host_online
                      ? "#22c55e"
                      : "var(--text-muted)",
                }}
              />
              <span>
                {isControlled
                  ? `正在被「${controllerNames.join("、")}」控制`
                  : `本机被控: ${snap.host_online ? "在线" : "未启动"}`}
              </span>
            </button>
          )}
        </div>

        <div className="statusbar-right">
          {!isDevInstance && snap.latest_update?.has_update && (
            <>
              <button
                type="button"
                className="update-pill"
                onClick={() => setUpdateModal({ open: true, autoStart: false })}
              >
                <ArrowUpCircle size={12} />
                <span>新版本 v{snap.latest_update.latest_version}</span>
              </button>
              <span className="statusbar-sep" />
            </>
          )}
          <span className="tabular">
            {[
              lanCount ? `${lanCount} 台局域网设备` : "",
              totalCount || !lanCount ? `${onlineCount} / ${totalCount} 台在线` : "",
              connCount > 0 ? `${connCount} 个连接中` : "",
            ].filter(Boolean).join(" · ")}
          </span>
        </div>
      </footer>

      {takeover && sharedDevice && (
        <RdpLoginModal key={takeover.id} device={sharedDevice} takeover={takeover}
          onClose={() => { void api.answerTakeover(takeover.id).catch(() => {}); }} />
      )}
      {login && !takeover && (
        <RdpLoginModal key={login.id} device={login} onClose={() => setLogin(null)} />
      )}
      {deviceModal.open && (
        <DeviceModal
          initialLan={deviceModal.lan}
          defaultRdpClient={snap?.config.default_rdp_client}
          editing={deviceModal.editing}
          existingGroups={existingGroups}
          onClose={() => setDeviceModal({ open: false, editing: null })}
          onToast={pushToast}
        />
      )}
      {deleteTarget && (
        <DeleteConfirmModal
          device={deleteTarget}
          onClose={() => setDeleteTarget(null)}
          onToast={pushToast}
        />
      )}
      {manageGroupsOpen && (
        <ManageGroupsModal
          groups={groupEntries}
          onClose={() => setManageGroupsOpen(false)}
          onRenamed={(oldName, newName) => {
            if (selectedGroup === oldName) setSelectedGroup(newName);
          }}
          onDeleted={(name) => {
            if (selectedGroup === name) setSelectedGroup(null);
          }}
          onToast={pushToast}
        />
      )}
      {!isDevInstance && updateModal.open && snap.latest_update && (
        <UpdateModal
          info={snap.latest_update}
          autoStart={updateModal.autoStart}
          onClose={() => setUpdateModal({ open: false, autoStart: false })}
          onToast={pushToast}
        />
      )}

      <div className="toast-stack">
        {!isDevInstance && snap.latest_update?.has_update &&
          dismissedUpdateVer !== snap.latest_update.latest_version &&
          !updateModal.open &&
          tab !== "settings" && (
            <div className="update-toast-card">
              <div className="update-toast-head">
                <span className="update-toast-title">
                  <ArrowUpCircle size={15} style={{ color: "#22c55e", flexShrink: 0 }} />
                  <span>发现新版本 v{snap.latest_update.latest_version}</span>
                </span>
                <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                  {snap.latest_update.asset_size > 0 && (
                    <span className="mono" style={{ fontSize: 11, color: "var(--text-muted)" }}>
                      {(snap.latest_update.asset_size / (1024 * 1024)).toFixed(1)} MB
                    </span>
                  )}
                  <button
                    type="button"
                    className="icon-mini-btn"
                    title="暂不提示"
                    onClick={() => setDismissedUpdateVer(snap.latest_update!.latest_version)}
                  >
                    <X size={13} />
                  </button>
                </div>
              </div>
              <div className="update-toast-notes">
                {formatReleaseNotes(
                  snap.latest_update.release_notes,
                  `${snap.latest_update.release_name} 已发布。`
                )}
              </div>
              <div className="update-toast-actions">
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => setUpdateModal({ open: true, autoStart: false })}
                >
                  详情
                </button>
                {snap.latest_update.download_url ? (
                  <button
                    type="button"
                    className="btn btn-sm btn-primary"
                    onClick={() => {
                      setDismissedUpdateVer(snap.latest_update!.latest_version);
                      setUpdateModal({ open: true, autoStart: true });
                    }}
                  >
                    <Download size={12} />
                    立即更新
                  </button>
                ) : (
                  <button
                    type="button"
                    className="btn btn-sm btn-primary"
                    onClick={() => api.openUrl(snap.latest_update!.html_url)}
                  >
                    前往下载
                  </button>
                )}
              </div>
            </div>
          )}
        {toasts.map((t) => {
          const dotColor =
            t.kind === "success"
              ? "#22c55e"
              : t.kind === "warn"
                ? "#f59e0b"
                : t.kind === "error"
                  ? "#ef4444"
                  : "#60a5fa";
          return (
            <div key={t.id} className="toast-item">
              <span className="toast-dot" style={{ background: dotColor }} />
              <span>{t.message}</span>
            </div>
          );
        })}
      </div>
    </div>
  );
}
