import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { AppWindow, Power, RefreshCw, Terminal } from "lucide-react";
import { api, isDevInstance, resolveEffectiveTheme } from "../api";
import { clientLabel, clientOf, isLan, requestTrayLogin } from "../rdp";
import type { AppSnapshot, DeviceConfig } from "../types";

function TrayOsIcon({ os }: { os: string }) {
  if (os === "macos") {
    return (
      <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
        <path d="M18.71 19.5c-.83 1.24-1.71 2.45-3.05 2.47-1.34.03-1.77-.79-3.29-.79-1.53 0-2 .77-3.27.82-1.31.05-2.3-1.32-3.14-2.53C4.25 17 2.94 12.45 4.7 9.39c.87-1.52 2.43-2.48 4.12-2.51 1.28-.02 2.5.87 3.29.87.78 0 2.26-1.07 3.81-.91.65.03 2.47.26 3.64 1.98-.09.06-2.17 1.28-2.15 3.81.03 3.02 2.65 4.03 2.68 4.04-.03.07-.42 1.44-1.38 2.83M13 3.5c.73-.83 1.94-1.46 2.94-1.5.13 1.17-.34 2.35-1.04 3.19-.69.85-1.83 1.51-2.95 1.42-.15-1.15.41-2.35 1.05-3.11z" />
      </svg>
    );
  }
  if (os === "linux") return <Terminal size={14} strokeWidth={1.7} />;
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
      <path d="M3 5.55 10.35 4.5v7.05H3V5.55zm0 12.9 7.35 1.05v-7.05H3v6zm8.25 1.18L21 21v-8.55h-9.75v7.18zm0-15.26v7.18H21V3l-9.75 1.37z" />
    </svg>
  );
}

export function TrayMenuView() {
  const [snap, setSnap] = useState<AppSnapshot | null>(
    () => (window as unknown as { __QUICKDESK_INIT__?: AppSnapshot }).__QUICKDESK_INIT__ ?? null
  );
  const [spinOnce, setSpinOnce] = useState(false);
  const spinTimer = useRef<number | null>(null);

  const loadState = useCallback(() => {
    api.getState().then((s) => {
      setSnap(s);
      document.documentElement.dataset.theme = resolveEffectiveTheme(s.config.theme);
    });
  }, []);

  useEffect(() => {
    loadState();
    let unlistenState: (() => void) | undefined;
    let unlistenOpened: (() => void) | undefined;
    api.onStateChanged((s) => {
      setSnap(s);
      document.documentElement.dataset.theme = resolveEffectiveTheme(s.config.theme);
    }).then((fn) => {
      unlistenState = fn;
    });
    listen("tray-opened", () => {
      loadState();
    }).then((fn) => {
      unlistenOpened = fn;
    });

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        api.hideTrayMenu();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      unlistenState?.();
      unlistenOpened?.();
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [loadState]);

  useEffect(() => {
    const mode = snap?.config.theme;
    const apply = () => {
      document.documentElement.dataset.theme = resolveEffectiveTheme(mode);
    };
    apply();
    if (mode !== "dark" && mode !== "light" && window.matchMedia) {
      const mql = window.matchMedia("(prefers-color-scheme: dark)");
      mql.addEventListener("change", apply);
      return () => mql.removeEventListener("change", apply);
    }
  }, [snap?.config.theme]);

  const handleRefresh = async () => {
    if (spinTimer.current) window.clearTimeout(spinTimer.current);
    setSpinOnce(false);
    requestAnimationFrame(() => setSpinOnce(true));
    spinTimer.current = window.setTimeout(() => setSpinOnce(false), 620);
    try {
      await api.refreshOnline();
    } catch {
      // ignore if already refreshing
    }
  };

  const handleDeviceClick = async (dev: DeviceConfig, isConnOrConnecting: boolean) => {
    if (!isConnOrConnecting && dev.mode === "rdp" && clientOf(dev) === "quickrdp") {
      await requestTrayLogin(dev.id);
      return;
    }
    await api.hideTrayMenu();
    if (isConnOrConnecting) {
      await api.disconnectDevice(dev.id);
    } else {
      await api.connectDevice(dev.id);
    }
  };

  const devices = [...(snap?.config.devices ?? [])].sort((a, b) => {
    const ac = Boolean(snap?.connected[a.id]);
    const bc = Boolean(snap?.connected[b.id]);
    const ao = Boolean(snap?.online[a.peer_id]);
    const bo = Boolean(snap?.online[b.peer_id]);
    if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
    if (ac !== bc) return ac ? -1 : 1;
    if (ao !== bo) return ao ? -1 : 1;
    return a.name.localeCompare(b.name);
  });

  const hostOnline = Boolean(snap?.host_online);
  const hostRunning = Boolean(snap?.host_running);
  const controllerNames = Array.from(
    new Set((snap?.active_host_sessions ?? []).map((s) => s.client_name).filter(Boolean))
  );
  const isControlled = controllerNames.length > 0;

  const subText = isDevInstance
    ? "独立配置 · 本机被控已禁用"
    : isControlled
    ? `正在被「${controllerNames.join("、")}」控制`
    : hostOnline
      ? "本机被控在线"
      : hostRunning
        ? "本机被控连接中"
        : "本机被控未启";

  return (
    <div className="tray-shell">
      <div className="tray-card">
        <div className="tray-header">
          <div className="tray-header-text">
            <span className="tray-title">
              QuickDesk{isDevInstance && <span className="dev-badge">DEV</span>}
            </span>
            <span className="tray-sub-row" title={subText}>
              <span
                className={`tray-host-dot ${
                  isControlled ? "controlled" : hostOnline ? "online" : hostRunning ? "pending" : ""
                }`}
              />
              <span className="tray-sub">{subText}</span>
            </span>
          </div>
          <div className="tray-header-actions">
            <button
              type="button"
              className="tray-icon-btn"
              title="刷新在线状态"
              onClick={handleRefresh}
            >
              <RefreshCw
                size={13}
                className={snap?.refreshing_online || spinOnce ? "spin-turn" : ""}
              />
            </button>
          </div>
        </div>

        <div className="tray-section-label">快捷连接</div>

        <div className="tray-devices">
          {devices.length === 0 ? (
            <div className="tray-empty">暂无设备，打开主界面添加</div>
          ) : (
            devices.map((dev) => {
              const isConn = Boolean(snap?.connected[dev.id]);
              const isConnecting = snap?.conn_states[dev.id] === "connecting";
              const isOnline = Boolean(snap?.online[dev.peer_id]);
              const isBusy = isConn || isConnecting;
              const lan = isLan(dev);
              const isOffline = !lan && !isOnline && !isBusy;
              const started = lan && snap?.modes[dev.id]?.includes("mstsc");
              return (
                <button
                  key={dev.id}
                  type="button"
                  disabled={isOffline}
                  className={`tray-dev-row ${isBusy ? "connected" : ""} ${isOffline ? "offline" : ""}`}
                  onClick={() => {
                    if (isOffline) return;
                    handleDeviceClick(dev, isBusy);
                  }}
                >
                  <span className="tray-dev-icon">
                    <TrayOsIcon os={dev.os} />
                  </span>
                  <span className="tray-dev-info">
                    <span className="tray-dev-name">{dev.name}</span>
                    <span className="tray-dev-meta">
                      {clientLabel(dev)} ·{" "}
                      {isConn ? (started ? "已启动" : "已连接") : isConnecting ? "连接中" : lan ? "LAN" : isOnline ? "在线" : "离线"}
                    </span>
                  </span>
                  <span className="tray-dev-right">
                    {isBusy ? (
                      <span className="tray-pill-disconnect">断开</span>
                    ) : isOnline || lan ? (
                      <>
                        <span className="tray-pill-connect">连接</span>
                        {!lan && <span className="tray-dot-online" />}
                      </>
                    ) : (
                      <span className="tray-dot-offline" />
                    )}
                  </span>
                </button>
              );
            })
          )}
        </div>

        <div className="tray-footer">
          <button
            type="button"
            className="tray-footer-btn"
            onClick={() => api.showMainWindow()}
          >
            <AppWindow size={14} />
            <span>{isDevInstance ? "打开开发版" : "打开 QuickDesk"}</span>
          </button>
          <button
            type="button"
            className="tray-footer-btn danger"
            onClick={() => api.quitApp()}
          >
            <Power size={14} />
            <span>{isDevInstance ? "退出开发版" : "退出 QuickDesk"}</span>
          </button>
        </div>
      </div>
    </div>
  );
}
