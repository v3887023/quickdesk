import { useCallback, useEffect, useRef, useState } from "react";
import {
  ArrowUpCircle,
  Copy,
  Download,
  ExternalLink,
  Eye,
  EyeOff,
  FolderOpen,
  Info,
  Keyboard,
  Monitor,
  Moon,
  RefreshCw,
  Server,
  Sliders,
  Sun,
  Wrench,
} from "lucide-react";
import { api, formatReleaseNotes, isDevInstance, supportsWorkspaceShortcuts } from "../api";
import type { AppSnapshot, RdpClient, UpdateProgress } from "../types";
import { ShortcutSettings } from "../workspace-lab/ShortcutSettings";

export type SettingsSection = "general" | "shortcuts" | "server" | "tools" | "about";

interface SettingsViewProps {
  snap: AppSnapshot;
  section: SettingsSection;
  scrollJumpSeq?: number;
  onChangeSection: (section: SettingsSection) => void;
  onToast: (kind: "info" | "success" | "warn" | "error", msg: string) => void;
}

const SECTION_ORDER: SettingsSection[] = ["general", "shortcuts", "server", "tools", "about"];

export function SettingsView({
  snap,
  section,
  scrollJumpSeq = 0,
  onChangeSection,
  onToast,
}: SettingsViewProps) {
  const [pasteStr, setPasteStr] = useState("");
  const [idServer, setIdServer] = useState(snap.config.server.id_server);
  const [relayServer, setRelayServer] = useState(snap.config.server.relay_server);
  const [srvKey, setSrvKey] = useState(snap.config.server.key);
  const [showKey, setShowKey] = useState(false);
  const [rdPath, setRdPath] = useState(snap.config.rustdesk_exe_path);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [updateProgress, setUpdateProgress] = useState<UpdateProgress | null>(null);
  const [mirrorMode, setMirrorMode] = useState(snap.config.update_mirror_mode || "auto");
  const [mirrorUrl, setMirrorUrl] = useState(snap.config.update_mirror_url || "");
  const layoutRef = useRef<HTMLDivElement | null>(null);
  const sectionRefs = useRef<Record<SettingsSection, HTMLElement | null>>({
    general: null,
    shortcuts: null,
    server: null,
    tools: null,
    about: null,
  });
  const ignoreScrollUntilRef = useRef(0);

  const scrollToSection = useCallback(
    (target: SettingsSection) => {
      ignoreScrollUntilRef.current = Date.now() + 550;
      onChangeSection(target);
      sectionRefs.current[target]?.scrollIntoView({ behavior: "smooth", block: "start" });
    },
    [onChangeSection]
  );

  useEffect(() => {
    if (scrollJumpSeq > 0) {
      const id = window.requestAnimationFrame(() => {
        scrollToSection(section);
      });
      return () => window.cancelAnimationFrame(id);
    }
  }, [scrollJumpSeq]);

  useEffect(() => {
    const scrollEl = layoutRef.current?.closest(".page-scroll");
    if (!scrollEl) return;

    const onScroll = () => {
      if (Date.now() < ignoreScrollUntilRef.current) return;
      if (scrollEl.scrollTop + scrollEl.clientHeight >= scrollEl.scrollHeight - 16) {
        if (section !== "about") onChangeSection("about");
        return;
      }
      const threshold = scrollEl.getBoundingClientRect().top + 80;
      let active: SettingsSection = "general";
      for (const key of SECTION_ORDER) {
        const el = sectionRefs.current[key];
        if (el && el.getBoundingClientRect().top <= threshold) {
          active = key;
        }
      }
      if (active !== section) {
        onChangeSection(active);
      }
    };

    scrollEl.addEventListener("scroll", onScroll, { passive: true });
    return () => scrollEl.removeEventListener("scroll", onScroll);
  }, [section, onChangeSection]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    api.onUpdateProgress((p) => {
      setUpdateProgress(p);
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    setIdServer(snap.config.server.id_server);
    setRelayServer(snap.config.server.relay_server);
    setSrvKey(snap.config.server.key);
    setRdPath(snap.config.rustdesk_exe_path);
    setMirrorMode(snap.config.update_mirror_mode || "auto");
    setMirrorUrl(snap.config.update_mirror_url || "");
  }, [
    snap.config.server.id_server,
    snap.config.server.relay_server,
    snap.config.server.key,
    snap.config.rustdesk_exe_path,
    snap.config.update_mirror_mode,
    snap.config.update_mirror_url,
  ]);

  const updateGeneral = async (patch: {
    minimizeToTray?: boolean;
    autoRefreshOnline?: boolean;
    autoCheckUpdate?: boolean;
    hideRdpBar?: boolean;
    rdpAudioMode?: number;
    rdpRedirectClipboard?: boolean;
    theme?: string;
    autostart?: boolean;
  }) => {
    try {
      await api.updateGeneralSettings({
        minimizeToTray: patch.minimizeToTray ?? snap.config.minimize_to_tray,
        autoRefreshOnline: patch.autoRefreshOnline ?? snap.config.auto_refresh_online,
        autoCheckUpdate: !isDevInstance && (patch.autoCheckUpdate ?? snap.config.auto_check_update),
        hideRdpBar: patch.hideRdpBar ?? snap.config.hide_rdp_bar,
        rdpAudioMode: patch.rdpAudioMode ?? snap.config.rdp_audio_mode,
        rdpRedirectClipboard: patch.rdpRedirectClipboard ?? snap.config.rdp_redirect_clipboard,
        theme: patch.theme ?? snap.config.theme,
        autostart: !isDevInstance && (patch.autostart ?? snap.autostart_enabled),
      });
      if (patch.autostart !== undefined) {
        onToast("success", patch.autostart ? "已开启开机静默自启" : "已关闭开机自启");
      }
      if (patch.hideRdpBar !== undefined) {
        onToast(
          "info",
          patch.hideRdpBar ? "已开启：全屏 RDP 隐藏顶部工具条" : "已关闭：全屏 RDP 显示顶部工具条"
        );
      }
    } catch (e) {
      onToast("error", String(e));
    }
  };

  return (
    <div className="settings-layout" ref={layoutRef}>
      {/* Left Category Nav */}
      <nav className="settings-nav">
        <button
          type="button"
          className={`settings-nav-btn ${section === "general" ? "active" : ""}`}
          onClick={() => scrollToSection("general")}
        >
          <Sliders size={14} strokeWidth={1.8} />
          <span>常规</span>
        </button>
        {supportsWorkspaceShortcuts && (
          <button type="button" className={`settings-nav-btn ${section === "shortcuts" ? "active" : ""}`}
            onClick={() => scrollToSection("shortcuts")}>
            <Keyboard size={14} strokeWidth={1.8} />
            <span>快捷键</span>
          </button>
        )}
        <button
          type="button"
          className={`settings-nav-btn ${section === "server" ? "active" : ""}`}
          onClick={() => scrollToSection("server")}
        >
          <Server size={14} strokeWidth={1.8} />
          <span>中继服务器</span>
        </button>
        {!isDevInstance && (
          <button
            type="button"
            className={`settings-nav-btn ${section === "tools" ? "active" : ""}`}
            onClick={() => scrollToSection("tools")}
          >
            <Wrench size={14} strokeWidth={1.8} />
            <span>实用工具</span>
          </button>
        )}
        <button
          type="button"
          className={`settings-nav-btn ${section === "about" ? "active" : ""}`}
          onClick={() => scrollToSection("about")}
        >
          <Info size={14} strokeWidth={1.8} />
          <span>关于</span>
        </button>
      </nav>

      {/* Right Stacked Content Pane */}
      <div className="settings-sections">
        <section
          className="settings-section"
          ref={(el) => {
            sectionRefs.current.general = el;
          }}
        >
          <div className="card">
            <div className="card-header">
              <div className="card-title-row">
                <Sliders size={15} style={{ color: "var(--text-muted)" }} />
                <span>常规</span>
              </div>
              <div className="segmented">
                <button
                  className={`seg-btn ${
                    snap.config.theme !== "light" && snap.config.theme !== "dark" ? "active" : ""
                  }`}
                  onClick={() => updateGeneral({ theme: "system" })}
                >
                  <span style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
                    <Monitor size={12} /> 跟随系统
                  </span>
                </button>
                <button
                  className={`seg-btn ${snap.config.theme === "light" ? "active" : ""}`}
                  onClick={() => updateGeneral({ theme: "light" })}
                >
                  <span style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
                    <Sun size={12} /> 浅色
                  </span>
                </button>
                <button
                  className={`seg-btn ${snap.config.theme === "dark" ? "active" : ""}`}
                  onClick={() => updateGeneral({ theme: "dark" })}
                >
                  <span style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
                    <Moon size={12} /> 深色
                  </span>
                </button>
              </div>
            </div>

            <div className="card-body">
              {isDevInstance && (
                <p style={{ color: "var(--text-secondary)" }}>
                  开发版使用独立配置，仅用于主控测试。已关闭开机自启、版本更新和本机 RDP 设置修改。
                </p>
              )}
              <label className="setting-row">
                <span>新设备默认 RDP 客户端</span>
                <select className="select settings-rdp-client" value={snap.config.default_rdp_client ?? ""}
                  onChange={async e => {
                    try {
                      await api.setDefaultRdpClient((e.target.value || null) as RdpClient | null);
                    } catch (error) {
                      onToast("error", String(error));
                    }
                  }}>
                  <option value="">按连接方式</option>
                  <option value="quickrdp">QuickRDP</option>
                  <option value="mstsc">系统远程桌面 (mstsc)</option>
                </select>
              </label>
              {[
                {
                  label: "关闭窗口时最小化到托盘",
                  checked: snap.config.minimize_to_tray,
                  onToggle: () => updateGeneral({ minimizeToTray: !snap.config.minimize_to_tray }),
                },
                {
                  label: "开机静默启动到托盘",
                  productionOnly: true,
                  checked: snap.autostart_enabled,
                  onToggle: () => updateGeneral({ autostart: !snap.autostart_enabled }),
                },
                {
                  label: "每 30 秒自动刷新在线状态",
                  checked: snap.config.auto_refresh_online,
                  onToggle: () =>
                    updateGeneral({ autoRefreshOnline: !snap.config.auto_refresh_online }),
                },
                {
                  label: "启动时自动检查更新",
                  productionOnly: true,
                  checked: snap.config.auto_check_update,
                  onToggle: () =>
                    updateGeneral({ autoCheckUpdate: !snap.config.auto_check_update }),
                },
                {
                  label: "隐藏 mstsc 全屏顶部工具条",
                  productionOnly: true,
                  hint: "Ctrl+Alt+Break",
                  checked: snap.config.hide_rdp_bar,
                  onToggle: () => updateGeneral({ hideRdpBar: !snap.config.hide_rdp_bar }),
                },
                {
                  label: "RDP 剪贴板共享",
                  productionOnly: true,
                  checked: snap.config.rdp_redirect_clipboard,
                  onToggle: () =>
                    updateGeneral({
                      rdpRedirectClipboard: !snap.config.rdp_redirect_clipboard,
                    }),
                },
                {
                  label: "保留远端系统动画（QuickRDP）",
                  hint: "重新连接后生效",
                  checked: snap.config.rdp_keep_animations,
                  onToggle: async () => {
                    try {
                      await api.setRdpKeepAnimations(!snap.config.rdp_keep_animations);
                    } catch (error) {
                      onToast("error", String(error));
                    }
                  },
                },
              ].filter((item) => !isDevInstance || !item.productionOnly).map((item) => (
                <div
                  key={item.label}
                  className="setting-row"
                  style={{ cursor: "pointer" }}
                  onClick={item.onToggle}
                >
                  <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
                    <span>{item.label}</span>
                    {item.hint && <span className="kbd-hint">{item.hint}</span>}
                  </span>
                  <button
                    type="button"
                    role="switch"
                    aria-label={item.label}
                    aria-checked={item.checked}
                    className={`switch ${item.checked ? "on" : ""}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      item.onToggle();
                    }}
                  >
                    <span className="switch-thumb" />
                  </button>
                </div>
              ))}

              {!isDevInstance && (
                <div className="setting-row">
                  <span>RDP 声音播放</span>
                  <div className="segmented">
                    {(
                      [
                        [0, "本地播放"],
                        [2, "静音"],
                        [1, "远端播放"],
                      ] as const
                    ).map(([val, label]) => (
                      <button
                        key={val}
                        type="button"
                        className={`seg-btn ${snap.config.rdp_audio_mode === val ? "active" : ""}`}
                        onClick={() => updateGeneral({ rdpAudioMode: val })}
                      >
                        {label}
                      </button>
                    ))}
                  </div>
                </div>
              )}
              {!isDevInstance && (<>
              {snap.autostart_enabled && (
                <div className="setting-row">
                  <div>
                    自启路径
                    {snap.autostart_path_mismatch && (
                      <span className="pill pill-amber" style={{ marginLeft: 8 }}>路径不一致</span>
                    )}
                    <div className="setting-path">{snap.autostart_path || "无法识别自启路径"}</div>
                  </div>
                  {snap.autostart_path_mismatch && (
                    <button
                      type="button"
                      className="btn btn-sm"
                      onClick={async () => {
                        try {
                          await api.syncAutostartPath();
                          onToast("success", "已对齐开机自启路径");
                        } catch (e) {
                          onToast("error", String(e));
                        }
                      }}
                    >
                      <RefreshCw size={13} /> 一键对齐
                    </button>
                  )}
                </div>
              )}
              <div className="setting-row">
                <div>
                  安装位置
                  <div className="setting-path">{snap.current_exe_path}</div>
                </div>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => api.openInstallDir().catch((e) => onToast("error", String(e)))}
                >
                  <FolderOpen size={14} /> 打开目录
                </button>
              </div>
              {snap.last_update_error && (
                <div className="setting-row">
                  <div>
                    <span style={{ color: "var(--pill-rose-fg)" }}>上次更新失败</span>
                    <div className="setting-path">{snap.last_update_error}</div>
                  </div>
                </div>
              )}
              </>)}
            </div>
          </div>
        </section>

        {supportsWorkspaceShortcuts && (
          <section className="settings-section" ref={el => { sectionRefs.current.shortcuts = el; }}>
            <ShortcutSettings bindings={snap.config.workspace_shortcuts} />
          </section>
        )}

        <section
          className="settings-section"
          ref={(el) => {
            sectionRefs.current.server = el;
          }}
        >
          <div className="card">
            <div className="card-header">
              <div className="card-title-row">
                <Server size={15} style={{ color: "var(--text-muted)" }} />
                <span>中继服务器</span>
              </div>
              {!isDevInstance && (
                <button
                  className="btn btn-sm"
                  onClick={async () => {
                    try {
                      const srv = await api.importLocalRustdesk();
                      setIdServer(srv.id_server);
                      setRelayServer(srv.relay_server);
                      setSrvKey(srv.key);
                      onToast("success", "已导入本机 RustDesk 配置，请点击保存");
                    } catch (e) {
                      onToast("warn", String(e));
                    }
                  }}
                >
                  从本机导入
                </button>
              )}
            </div>

            <div className="card-body" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <div style={{ display: "flex", gap: 8 }}>
                <input
                  className="input"
                  value={pasteStr}
                  onChange={(e) => setPasteStr(e.target.value)}
                  placeholder="粘贴 RustDesk 配置串..."
                />
                <button
                  className="btn"
                  onClick={async () => {
                    try {
                      const srv = await api.parseRustdeskConfig(pasteStr);
                      setIdServer(srv.id_server);
                      setRelayServer(srv.relay_server);
                      setSrvKey(srv.key);
                      onToast("success", "配置串解析成功，请点击保存");
                    } catch (e) {
                      onToast("error", String(e));
                    }
                  }}
                >
                  解析
                </button>
              </div>

              <div className="field-row">
                <div className="field">
                  <label className="field-label">ID 服务器</label>
                  <input
                    className="input"
                    value={idServer}
                    onChange={(e) => setIdServer(e.target.value)}
                    placeholder="remote.example.com"
                  />
                </div>
                <div className="field">
                  <label className="field-label">中继服务器</label>
                  <input
                    className="input"
                    value={relayServer}
                    onChange={(e) => setRelayServer(e.target.value)}
                    placeholder="留空则同 ID 服务器"
                  />
                </div>
              </div>

              <div className="field-row">
                <div className="field">
                  <label className="field-label">公钥 Key</label>
                  <div style={{ display: "flex", gap: 6 }}>
                    <input
                      className="input"
                      type={showKey ? "text" : "password"}
                      value={srvKey}
                      onChange={(e) => setSrvKey(e.target.value)}
                      placeholder="服务端公钥"
                    />
                    <button
                      className="btn"
                      style={{ width: 34, padding: 0 }}
                      onClick={() => setShowKey(!showKey)}
                    >
                      {showKey ? <EyeOff size={14} /> : <Eye size={14} />}
                    </button>
                  </div>
                </div>
                <div className="field">
                  <label className="field-label">原版 RustDesk 路径</label>
                  <input
                    className="input"
                    value={rdPath}
                    onChange={(e) => setRdPath(e.target.value)}
                    placeholder="可选"
                  />
                </div>
              </div>

              <div style={{ display: "flex", justifyContent: "flex-end" }}>
                <button
                  className="btn btn-primary"
                  onClick={async () => {
                    try {
                      await api.saveServerSettings(
                        {
                          id_server: idServer,
                          relay_server: relayServer,
                          key: srvKey,
                        },
                        rdPath
                      );
                      onToast("success", "服务器配置已保存");
                    } catch (e) {
                      onToast("error", String(e));
                    }
                  }}
                >
                  保存配置
                </button>
              </div>
            </div>
          </div>
        </section>

        {!isDevInstance && (
          <section
            className="settings-section"
            ref={(el) => {
              sectionRefs.current.tools = el;
            }}
          >
            <div className="card">
              <div className="card-header">
                <div className="card-title-row">
                  <Wrench size={15} style={{ color: "var(--text-muted)" }} />
                  <span>实用工具</span>
                </div>
              </div>
              <div className="card-body">
                <div className="setting-row">
                  <span>禁用客户端 RDP UDP（解决部分网络卡顿）</span>
                  <button
                    className="btn btn-sm"
                    onClick={() => {
                      navigator.clipboard.writeText(
                        'REG ADD "HKLM\\SOFTWARE\\Policies\\Microsoft\\Windows NT\\Terminal Services\\Client" /v fClientDisableUDP /t REG_DWORD /d 1 /f'
                      );
                      onToast("success", "已复制命令");
                    }}
                  >
                    <Copy size={12} />
                    复制命令
                  </button>
                </div>
              </div>
            </div>
          </section>
        )}

        <section
          className="settings-section"
          ref={(el) => {
            sectionRefs.current.about = el;
          }}
        >
          <div className="card">
            <div className="card-header">
              <div className="card-title-row">
                <Info size={15} style={{ color: "var(--text-muted)" }} />
                <span>{isDevInstance ? "关于 QuickDesk Dev" : "关于 QuickDesk"}</span>
              </div>
              {!isDevInstance && (
                <button
                  type="button"
                  className="btn btn-sm"
                  disabled={snap.update_checking || installingUpdate}
                  onClick={async () => {
                    try {
                      await api.checkUpdate();
                    } catch {
                      // toast emitted by backend
                    }
                  }}
                >
                  <RefreshCw
                    size={12}
                    className={snap.update_checking ? "spin-turn" : ""}
                  />
                  {snap.update_checking ? "检查中..." : "检查更新"}
                </button>
              )}
            </div>
            <div className="card-body" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <div className="setting-row">
                <span>当前版本</span>
                <span className="pill pill-gray mono">v{snap.app_version}</span>
              </div>

              <div className="setting-row">
                <span>GitHub 仓库</span>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => api.openUrl("https://github.com/v3887023/quickdesk")}
                >
                  <ExternalLink size={12} />
                  v3887023/quickdesk
                </button>
              </div>

              {!isDevInstance && (
                <div className="setting-row">
                  <span>更新下载通道</span>
                  <div className="segmented">
                    {(
                      [
                        ["auto", "自动加速"],
                        ["direct", "仅直连"],
                        ["custom", "自定义"],
                      ] as const
                    ).map(([m, label]) => (
                      <button
                        key={m}
                        type="button"
                        className={`seg-btn ${mirrorMode === m ? "active" : ""}`}
                        onClick={async () => {
                          setMirrorMode(m);
                          if (m !== "custom") {
                            try {
                              await api.saveUpdateMirror(m, mirrorUrl);
                              onToast(
                                "success",
                                m === "auto" ? "已切换为自动国内加速" : "已切换为仅 GitHub 直连"
                              );
                            } catch (e) {
                              onToast("error", String(e));
                            }
                          }
                        }}
                      >
                        {label}
                      </button>
                    ))}
                  </div>
                </div>
              )}

              {!isDevInstance && mirrorMode === "custom" && (
                <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
                  <input
                    className="input mono"
                    value={mirrorUrl}
                    onChange={(e) => setMirrorUrl(e.target.value)}
                    placeholder="https://gh-proxy.org/"
                  />
                  <button
                    type="button"
                    className="btn btn-primary"
                    onClick={async () => {
                      try {
                        await api.saveUpdateMirror("custom", mirrorUrl);
                        onToast("success", "自定义加速镜像已保存");
                      } catch (e) {
                        onToast("error", String(e));
                      }
                    }}
                  >
                    保存
                  </button>
                </div>
              )}

              {!isDevInstance && snap.latest_update?.has_update && (
                <div
                  style={{
                    marginTop: 4,
                    padding: 12,
                    borderRadius: 10,
                    border: "1px solid var(--border-strong)",
                    background: "var(--bg-subtle)",
                    display: "flex",
                    flexDirection: "column",
                    gap: 10,
                  }}
                >
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                    <span style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 13, fontWeight: 600 }}>
                      <ArrowUpCircle size={15} style={{ color: "#22c55e" }} />
                      发现新版本 v{snap.latest_update.latest_version}
                    </span>
                    {snap.latest_update.asset_size > 0 && (
                      <span className="mono" style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                        {(snap.latest_update.asset_size / (1024 * 1024)).toFixed(1)} MB
                      </span>
                    )}
                  </div>

                  {snap.latest_update.release_notes && (
                    <div className="release-notes-box">
                      {formatReleaseNotes(snap.latest_update.release_notes, "")}
                    </div>
                  )}

                  {installingUpdate && updateProgress && (
                    <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                      <div
                        style={{
                          display: "flex",
                          justifyContent: "space-between",
                          fontSize: 12,
                          color: "var(--text-secondary)",
                        }}
                      >
                        <span>{updateProgress.stage}</span>
                        <span className="mono">
                          {updateProgress.percent}%
                          {updateProgress.speed_bps && updateProgress.speed_bps > 0
                            ? updateProgress.speed_bps >= 1024 * 1024
                              ? ` · ${(updateProgress.speed_bps / (1024 * 1024)).toFixed(1)} MB/s`
                              : ` · ${Math.round(updateProgress.speed_bps / 1024)} KB/s`
                            : ""}
                        </span>
                      </div>
                      <div className="progress-track">
                        <div className="progress-fill" style={{ width: `${updateProgress.percent}%` }} />
                      </div>
                    </div>
                  )}

                  <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
                    <button
                      type="button"
                      className="btn btn-sm"
                      disabled={installingUpdate}
                      onClick={() => api.openUrl(snap.latest_update!.html_url)}
                    >
                      <ExternalLink size={12} />
                      查看更新日志
                    </button>
                    {snap.latest_update.download_url && (
                      <button
                        type="button"
                        className="btn btn-sm btn-primary"
                        disabled={installingUpdate}
                        onClick={async () => {
                          setInstallingUpdate(true);
                          try {
                            await api.installUpdate();
                          } catch (e) {
                            setInstallingUpdate(false);
                            onToast("error", String(e));
                          }
                        }}
                      >
                        <Download size={12} />
                        {installingUpdate ? "正在更新..." : "立即下载并更新"}
                      </button>
                    )}
                  </div>
                </div>
              )}
            </div>
          </div>
        </section>
      </div>
    </div>
  );
}
