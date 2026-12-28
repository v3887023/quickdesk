import { useEffect, useRef, useState, type RefObject } from "react";
import {
  ChevronDown,
  ChevronRight,
  ArrowUpRight,
  Copy,
  Edit3,
  List,
  Monitor,
  MoreHorizontal,
  Pin,
  Plus,
  RefreshCw,
  Search,
  SlidersHorizontal,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import { api, isDevInstance, maskId, modeLabel, presetLabel } from "../api";
import { clientLabel, clientOf, dualPresets, isDual, isLan, isOnline as knownOnline, workspaceMode } from "../rdp";
import { MacIcon } from "./MacIcon";
import type { AppSnapshot, DeviceConfig, RdpClient } from "../types";

interface DevicesViewProps {
  snap: AppSnapshot;
  selectedGroup: string | null;
  onSelectGroup: (group: string | null) => void;
  searchQuery: string;
  onSearchChange: (q: string) => void;
  searchInputRef: RefObject<HTMLInputElement>;
  onRefresh: () => void;
  onAddDevice: () => void;
  onAddLan: () => void;
  onConnect: (device: DeviceConfig, client?: RdpClient) => void;
  onEditDevice: (dev: DeviceConfig) => void;
  onAskDelete: (dev: DeviceConfig) => void;
  onOpenManageGroups: () => void;
  onOpenSettingsTab: () => void;
  onToast: (kind: "info" | "success" | "warn" | "error", msg: string) => void;
}

function OsIcon({ os }: { os: string }) {
  if (os === "macos") return <MacIcon />;
  if (os === "linux") return <Terminal size={15} strokeWidth={1.7} />;
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
      <path d="M3 5.55 10.35 4.5v7.05H3V5.55zm0 12.9 7.35 1.05v-7.05H3v6zm8.25 1.18L21 21v-8.55h-9.75v7.18zm0-15.26v7.18H21V3l-9.75 1.37z" />
    </svg>
  );
}

const QUICK_PRESETS = [
  { key: "fullscreen_auto", title: "自适应", sub: "匹配本机" },
  { key: "multimon", title: "多屏", sub: "双屏 / 多显示器" },
  { key: "4k_fullscreen", title: "4K", sub: "3840×2160" },
  { key: "2k_fullscreen", title: "2K", sub: "2560×1440" },
  { key: "1080p_fullscreen", title: "1080P", sub: "1920×1080" },
] as const;

const TAB_PRESETS = [...QUICK_PRESETS.filter(p => p.key !== "multimon"), ...dualPresets];

export function DevicesView({
  snap,
  selectedGroup,
  onSelectGroup,
  searchQuery,
  onSearchChange,
  searchInputRef,
  onRefresh,
  onAddDevice,
  onAddLan,
  onConnect,
  onEditDevice,
  onAskDelete,
  onOpenManageGroups,
  onOpenSettingsTab,
  onToast,
}: DevicesViewProps) {
  const [menuOpenId, setMenuOpenId] = useState<string | null>(null);
  const [resOpenId, setResOpenId] = useState<string | null>(null);
  const [customW, setCustomW] = useState("2560");
  const [customH, setCustomH] = useState("1440");
  const [addingGroup, setAddingGroup] = useState(false);
  const [newGroupName, setNewGroupName] = useState("");
  const [spinOnce, setSpinOnce] = useState(false);
  const [onlyOnline, setOnlyOnline] = useState(false);
  const [onlyPinned, setOnlyPinned] = useState(false);
  const [osFilter, setOsFilter] = useState<"windows" | "macos" | "linux" | null>(null);
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>({});
  const spinTimer = useRef<number | null>(null);

  useEffect(() => {
    const close = () => {
      setMenuOpenId(null);
      setResOpenId(null);
    };
    window.addEventListener("click", close);
    return () => window.removeEventListener("click", close);
  }, []);

  const triggerSync = () => {
    if (spinTimer.current) window.clearTimeout(spinTimer.current);
    setSpinOnce(false);
    requestAnimationFrame(() => setSpinOnce(true));
    spinTimer.current = window.setTimeout(() => setSpinOnce(false), 660);
    onRefresh();
  };

  const devs = snap.config.devices;
  const hasServer =
    Boolean(snap.config.server.id_server.trim()) && Boolean(snap.config.server.key.trim());
  const onlineCount = devs.filter((d) => knownOnline(d, snap)).length;
  const pinnedCount = devs.filter((d) => d.pinned).length;
  const systems = [
    { os: "windows", label: "Windows" },
    { os: "macos", label: "Mac" },
    { os: "linux", label: "Linux" },
  ] as const;

  const groupCounts = new Map<string, number>();
  for (const g of snap.config.groups ?? []) {
    const t = g.trim();
    if (t) groupCounts.set(t, 0);
  }
  for (const d of devs) {
    const g = d.group.trim();
    if (g) groupCounts.set(g, (groupCounts.get(g) ?? 0) + 1);
  }
  const groups = Array.from(groupCounts.entries()).sort((a, b) => a[0].localeCompare(b[0]));

  const submitNewGroup = async () => {
    const trimmed = newGroupName.trim();
    setAddingGroup(false);
    setNewGroupName("");
    if (!trimmed) return;
    try {
      await api.addGroup(trimmed);
      onToast("success", `已新建分组「${trimmed}」`);
    } catch (e) {
      onToast("error", String(e));
    }
  };

  const q = searchQuery.trim().toLowerCase();
  const filtered = devs
    .filter((d) => {
      if (onlyOnline && !knownOnline(d, snap)) return false;
      if (onlyPinned && !d.pinned) return false;
      if (osFilter !== null && d.os !== osFilter) return false;
      if (selectedGroup !== null && d.group.trim() !== selectedGroup) return false;
      if (!q) return true;
      return (
        d.name.toLowerCase().includes(q) ||
        d.peer_id.toLowerCase().includes(q) ||
        d.group.toLowerCase().includes(q)
      );
    })
    .sort((a, b) => {
      const ac = snap.connected[a.id] ? 1 : 0;
      const bc = snap.connected[b.id] ? 1 : 0;
      const ao = snap.online[a.peer_id] ? 1 : 0;
      const bo = snap.online[b.peer_id] ? 1 : 0;
      return (
        Number(b.pinned) - Number(a.pinned) ||
        bc - ac ||
        bo - ao ||
        b.last_connected_ts - a.last_connected_ts ||
        a.name.localeCompare(b.name)
      );
    });

  const iconSpinClass = snap.refreshing_online ? "spin-loop" : spinOnce ? "spin-once" : "";
  const hasAnyGrouped = filtered.some((d) => d.group.trim().length > 0);
  const showGroupedSections = selectedGroup === null && hasAnyGrouped;

  const groupedSections: Array<{
    key: string;
    label: string;
    items: DeviceConfig[];
  }> = [];
  if (showGroupedSections) {
    const map = new Map<string, DeviceConfig[]>();
    const ungrouped: DeviceConfig[] = [];
    for (const d of filtered) {
      const g = d.group.trim();
      if (g) {
        const arr = map.get(g) ?? [];
        arr.push(d);
        map.set(g, arr);
      } else {
        ungrouped.push(d);
      }
    }
    const keys = Array.from(map.keys()).sort((a, b) => a.localeCompare(b));
    for (const k of keys) {
      groupedSections.push({ key: k, label: k, items: map.get(k)! });
    }
    if (ungrouped.length > 0) {
      groupedSections.push({
        key: "__ungrouped__",
        label: "未分组",
        items: ungrouped,
      });
    }
  }

  const applyCustomRes = async (dev: DeviceConfig, w: number, h: number) => {
    if (w < 640 || w > 7680 || h < 480 || h > 4320) {
      onToast("warn", "分辨率范围需在 640×480 到 7680×4320 之间");
      return;
    }
    await api.setDevicePreset(dev.id, "custom", w, h, true);
    setResOpenId(null);
    onToast("info", `已切换「${dev.name}」为 ${w}×${h}（默认全屏）`);
  };

  const renderDeviceRow = (dev: DeviceConfig) => {
    const phase = snap.conn_states?.[dev.id];
    const isConn = phase === "connected" || Boolean(snap.connected[dev.id]);
    const isConnecting = phase === "connecting";
    const lan = isLan(dev);
    const isOnline = lan ? undefined : snap.online[dev.peer_id];
    const alternate = clientOf(dev) === "quickrdp" ? "mstsc" : "quickrdp";
    const connMode = snap.modes[dev.id];
    const hasTab = isConn && workspaceMode(connMode) === dev.mode;
    const statusMsg = snap.statuses[dev.id];

    return (
      <div
        key={dev.id}
        className="device-row"
        onDoubleClick={(e) => {
          if ((e.target as Element).closest("button, input, .dropdown-menu, .res-popover")) return;
          if (hasTab) {
            void api.focusRemoteTab(dev.id);
          } else if (!isConn && !isConnecting && isOnline !== false) {
            onConnect(dev);
          }
        }}
      >
        {/* Device Cell */}
        <div className="device-cell">
          <div className={`os-tile ${isConn || isConnecting ? "connected" : ""}`}>
            <OsIcon os={dev.os} />
          </div>
          <div className="dev-meta">
            <div className="dev-name-line">
              <span className="dev-name">{dev.name}</span>
              {dev.pinned && <Pin size={11} style={{ color: "#f59e0b", flexShrink: 0 }} />}
              {!showGroupedSections && dev.group.trim() && (
                <span className="pill pill-gray" style={{ padding: "1px 7px", fontSize: 10.5 }}>
                  {dev.group.trim()}
                </span>
              )}
            </div>
            <div className="dev-sub">
              <span>{clientLabel(dev)}</span>
              <span>·</span>
              {lan ? (
                <span className="mono">{dev.peer_id}:{dev.remote_port}</span>
              ) : (
                <>
                  <span>{dev.auth_mode === "trusted_key" ? "免密信任" : "密码"}</span>
                  <span>·</span>
                  <span className="mono">{maskId(dev.peer_id)}</span>
                </>
              )}
            </div>
          </div>
        </div>

        {/* Flexible Resolution / Mode Cell */}
        <div style={{ position: "relative" }} onClick={(e) => e.stopPropagation()}>
          {hasTab && dev.mode === "rdp" ? (
            <button type="button" className="res-trigger" title="调整本次会话的屏幕数量、分辨率和缩放"
              onClick={() => api.showDisplaySettings(dev.id).catch(() => onToast("error", "无法打开显示设置"))}>
              <Monitor size={14} />显示设置
            </button>
          ) : dev.mode === "quickview" ? (
            <span className="rdp-tip" title="仅在本次安全连接有效时共享">
              Mac 主屏{isConn && (hasTab ? " · 标签页" : " · 独立窗口")}
            </span>
          ) : dev.mode === "rdp" ? (
            <>
              <button
                type="button"
                disabled={isConn || isConnecting}
                className={`res-trigger ${resOpenId === dev.id ? "active" : ""}`}
                onClick={() => {
                  setMenuOpenId(null);
                  if (resOpenId === dev.id) {
                    setResOpenId(null);
                  } else {
                    setCustomW(String(dev.rdp_width >= 640 ? dev.rdp_width : 3840));
                    setCustomH(String(dev.rdp_height >= 480 ? dev.rdp_height : 2160));
                    setResOpenId(dev.id);
                  }
                }}
              >
                <span className="tabular">{presetLabel(dev)}</span>
                <ChevronDown size={12} style={{ color: "var(--text-muted)" }} />
              </button>

              {resOpenId === dev.id && (
                <div className="res-popover">
                  <div className="res-popover-title">快捷分辨率</div>
                  <div className="res-preset-grid">
                    {(clientOf(dev) === "quickrdp" ? TAB_PRESETS : QUICK_PRESETS).map((p) => {
                      const active = dev.rdp_preset === p.key;
                      return (
                        <button
                          key={p.key}
                          type="button"
                          className={`res-preset-btn ${active ? "active" : ""}`}
                          onClick={async () => {
                            await api.setDevicePreset(dev.id, p.key, undefined, undefined, !isDual(p.key));
                            setResOpenId(null);
                            onToast("info", `已切换「${dev.name}」为 ${p.title}`);
                          }}
                        >
                          <span className="res-preset-name">{p.title}</span>
                          <span className="res-preset-sub mono">{p.sub}</span>
                        </button>
                      );
                    })}
                  </div>

                  <div className="res-special-row">
                    <button
                      type="button"
                      className="btn btn-sm"
                      style={{ flex: 1, fontSize: 11 }}
                      onClick={() => applyCustomRes(dev, 3440, 1440)}
                    >
                      3440×1440 带鱼屏
                    </button>
                    <button
                      type="button"
                      className="btn btn-sm"
                      style={{ flex: 1, fontSize: 11 }}
                      onClick={() => applyCustomRes(dev, 2560, 1600)}
                    >
                      2560×1600 (16:10)
                    </button>
                  </div>

                  <div className="dropdown-sep" style={{ margin: "8px 0" }} />
                  <div className="res-popover-title">自定义宽高（默认全屏）</div>
                  <div className="res-custom-row">
                    <input
                      className="input mono"
                      style={{ height: 28, fontSize: 12, padding: "0 7px" }}
                      value={customW}
                      onChange={(e) => setCustomW(e.target.value.replace(/\D/g, ""))}
                      placeholder="宽"
                    />
                    <span style={{ color: "var(--text-muted)", fontSize: 12 }}>×</span>
                    <input
                      className="input mono"
                      style={{ height: 28, fontSize: 12, padding: "0 7px" }}
                      value={customH}
                      onChange={(e) => setCustomH(e.target.value.replace(/\D/g, ""))}
                      placeholder="高"
                    />
                    <button
                      type="button"
                      className="btn btn-sm btn-primary"
                      style={{ height: 28 }}
                      onClick={() =>
                        applyCustomRes(
                          dev,
                          parseInt(customW, 10) || 0,
                          parseInt(customH, 10) || 0
                        )
                      }
                    >
                      应用
                    </button>
                  </div>
                </div>
              )}
            </>
          ) : (
            <span style={{ fontSize: 12, color: "var(--text-muted)" }}>
              {modeLabel(dev.mode)} · 端口 {dev.remote_port}
            </span>
          )}
        </div>

        {/* Status Cell */}
        <div className="status-col">
          {isConn ? (
            <span className="pill pill-indigo">
              <span className="pill-dot" />
              {lan && connMode?.includes("mstsc") ? "LAN · 客户端已启动" :
                dev.mode === "quickview" && lan ? "已连接 · LAN" :
                connMode ? `已连接 · ${connMode}` : "已连接"}
            </span>
          ) : isConnecting ? (
            <span className="pill pill-amber">
              <span className="pill-dot" />
              {statusMsg?.startsWith("正在重连 ") || statusMsg?.startsWith("等待对方") || statusMsg === "正在核对原会话" || statusMsg === "正在接管桌面" ? statusMsg : "连接中"}
            </span>
          ) : lan ? (
            <span className="pill pill-indigo" title="直接连接局域网地址，不查询中继在线状态">LAN 直连</span>
          ) : isOnline === true ? (
            <span className="pill pill-green">
              <span className="pill-dot" />
              在线
            </span>
          ) : isOnline === false ? (
            <span className="pill pill-gray">
              <span className="pill-dot" />
              离线
            </span>
          ) : (
            <span className="pill pill-gray">未检测</span>
          )}
          {!isConn && statusMsg && (statusMsg.includes("失败") || statusMsg.includes("错误")) ? (
            <span className="status-sub" style={{ color: "var(--pill-rose-fg)" }} title={statusMsg}>
              {statusMsg}
            </span>
          ) : null}
        </div>

        {/* Actions Cell */}
        <div className="actions-col" onClick={(e) => e.stopPropagation()}>
          {hasTab && (
            <button type="button" className="btn btn-sm" style={{ padding: 5 }}
              title="切换到远程标签页" aria-label="切换到远程标签页"
              onClick={() => api.focusRemoteTab(dev.id)}>
              <ArrowUpRight size={15} />
            </button>
          )}
          {isConn ? (
            <button
              className="btn btn-sm btn-danger-soft"
              onClick={() => api.disconnectDevice(dev.id)}
            >
              断开
            </button>
          ) : isConnecting ? (
            <button
              className="btn btn-sm btn-danger-soft"
              onClick={() => api.disconnectDevice(dev.id)}
            >
              取消
            </button>
          ) : isOnline === false ? (
            <button className="btn btn-sm btn-offline" disabled title="设备离线">
              连接
            </button>
          ) : (
            <button
              className={`btn btn-sm ${isOnline || lan ? "btn-primary" : ""}`}
              title={`使用${clientLabel(dev)}连接`}
              onClick={() => onConnect(dev)}
            >
              连接
            </button>
          )}

          <button
            className="btn btn-sm"
            style={{ width: 28, padding: 0 }}
            aria-label="更多操作"
            title="更多操作"
            onClick={() => {
              setResOpenId(null);
              setMenuOpenId(menuOpenId === dev.id ? null : dev.id);
            }}
          >
            <MoreHorizontal size={14} />
          </button>

          {menuOpenId === dev.id && (
            <div className="dropdown-menu device-actions">
              {dev.mode === "rdp" && !isConn && !isConnecting && isOnline !== false && (
                <>
                  {dev.os === "windows" && dev.auth_mode === "trusted_key" && dev.peer_pk_b64 && (
                    <button className="dropdown-item" title="请求查看并操作当前桌面，需要对方同意"
                      onClick={() => {
                        setMenuOpenId(null);
                        api.joinSession(dev.id).catch(e => onToast("error", String(e)));
                      }}>
                      <Monitor size={13} />加入现有会话
                    </button>
                  )}
                  <button className="dropdown-item" onClick={() => {
                    setMenuOpenId(null);
                    onConnect(dev, alternate);
                  }}>
                    <ArrowUpRight size={13} />
                    {alternate === "quickrdp" ? "本次使用 QuickRDP" :
                      isDual(dev.rdp_preset) ? "本次使用系统 RDP（本地多屏）" : "本次使用系统 RDP"}
                  </button>
                  <div className="dropdown-sep" />
                </>
              )}
              <button
                className="dropdown-item"
                onClick={async () => {
                  setMenuOpenId(null);
                  const pinned = await api.toggleDevicePin(dev.id);
                  onToast("info", pinned ? `已置顶「${dev.name}」` : `已取消置顶`);
                }}
              >
                <Pin size={13} />
                {dev.pinned ? "取消置顶" : "置顶设备"}
              </button>
              <button
                className="dropdown-item"
                onClick={() => {
                  setMenuOpenId(null);
                  onEditDevice(dev);
                }}
              >
                <Edit3 size={13} />
                编辑设备
              </button>
              <button
                className="dropdown-item"
                onClick={() => {
                  setMenuOpenId(null);
                  navigator.clipboard.writeText(dev.peer_id);
                  onToast("success", lan ? "已复制 IP 地址" : "已复制设备 ID");
                }}
              >
                <Copy size={13} />
                {lan ? "复制 IP 地址" : "复制设备 ID"}
              </button>
              <div className="dropdown-sep" />
              <button
                className="dropdown-item danger"
                onClick={() => {
                  setMenuOpenId(null);
                  onAskDelete(dev);
                }}
              >
                <Trash2 size={13} />
                删除设备
              </button>
            </div>
          )}
        </div>
      </div>
    );
  };

  return (
    <div>
      {/* Workspace Group Actions & Search Bar */}
      <div className="filter-bar">
        <div className="filter-chips">
          {groups.length > 0 && (
            <>
              <button
                type="button"
                className={`filter-chip ${selectedGroup === null ? "active" : ""}`}
                onClick={() => onSelectGroup(null)}
              >
                <span>全部</span>
                <span className="chip-count">{devs.length}</span>
              </button>
              {groups.map(([gname, cnt]) => (
                <button
                  key={gname}
                  type="button"
                  className={`filter-chip ${selectedGroup === gname ? "active" : ""}`}
                  onClick={() => onSelectGroup(selectedGroup === gname ? null : gname)}
                >
                  <span>{gname}</span>
                  <span className="chip-count">{cnt}</span>
                </button>
              ))}
            </>
          )}

          {addingGroup ? (
            <input
              autoFocus
              className="input"
              style={{ width: 130, height: 28, fontSize: 12, borderRadius: 999 }}
              value={newGroupName}
              onChange={(e) => setNewGroupName(e.target.value)}
              placeholder="分组名回车..."
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  submitNewGroup();
                } else if (e.key === "Escape") {
                  setAddingGroup(false);
                  setNewGroupName("");
                }
              }}
              onBlur={() => {
                if (newGroupName.trim()) {
                  submitNewGroup();
                } else {
                  setAddingGroup(false);
                }
              }}
            />
          ) : (
            <button
              className="filter-chip"
              style={{ borderStyle: "dashed" }}
              onClick={() => setAddingGroup(true)}
            >
              <Plus size={12} />
              <span>新建分组</span>
            </button>
          )}

          {groups.length > 0 && (
            <button
              type="button"
              className="filter-chip"
              onClick={onOpenManageGroups}
            >
              <SlidersHorizontal size={12} />
              <span>管理分组</span>
            </button>
          )}
        </div>

        <div className="filter-right">
          <div className="search-box">
            <Search size={13} style={{ color: "var(--text-muted)", flexShrink: 0 }} />
            <input
              ref={searchInputRef}
              value={searchQuery}
              onChange={(e) => onSearchChange(e.target.value)}
              placeholder="搜索设备..."
            />
            {searchQuery && (
              <button className="icon-mini-btn" onClick={() => onSearchChange("")}>
                <X size={13} />
              </button>
            )}
            {!searchQuery && <span className="kbd-hint">Ctrl K</span>}
          </div>

          <button className="btn btn-sm" onClick={onAddDevice}>
            <Plus size={13} />
            添加设备
          </button>
        </div>
      </div>

      {/* Main Devices Table Card */}
      <div className="card">
        <div className="card-header">
          <div className="card-title-row">
            <List size={15} style={{ color: "var(--text-muted)" }} />
            <span>设备列表</span>
            <span className="pill pill-gray tabular">{filtered.length}</span>
          </div>

          <div className="card-header-right">
            <button
              type="button"
              className={`filter-chip header-filter ${onlyOnline ? "active" : ""}`}
              onClick={() => setOnlyOnline((v) => !v)}
            >
              <span>在线</span>
              <span className="chip-count">{onlineCount}</span>
            </button>

            {systems.map(({ os, label }) => {
              const count = devs.filter(d => d.os === os).length;
              const active = osFilter === os;
              if (os === "linux" && !count && !active) return null;
              return (
                <button
                  key={os}
                  type="button"
                  aria-pressed={active}
                  className={`filter-chip header-filter ${active ? "active" : ""}`}
                  onClick={() => setOsFilter(active ? null : os)}
                >
                  <span>{label}</span>
                  <span className="chip-count">{count}</span>
                </button>
              );
            })}

            {pinnedCount > 0 && (
              <button
                type="button"
                className={`filter-chip header-filter ${onlyPinned ? "active" : ""}`}
                onClick={() => setOnlyPinned((v) => !v)}
              >
                <span>置顶</span>
                <span className="chip-count">{pinnedCount}</span>
              </button>
            )}

            <span className="header-sep" />

            <button
              className="btn btn-sm"
              style={{ width: 28, padding: 0 }}
              title="同步在线状态"
              onClick={triggerSync}
              disabled={snap.refreshing_online}
            >
              <RefreshCw size={13} className={iconSpinClass} />
            </button>
          </div>
        </div>

        {devs.length === 0 ? (
          <div
            style={{
              padding: "46px 24px",
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              textAlign: "center",
              gap: 10,
            }}
          >
            <div className="os-tile" style={{ width: 44, height: 44 }}>
              <Monitor size={20} strokeWidth={1.7} />
            </div>
            <div style={{ fontSize: 15, fontWeight: 600 }}>还没有添加远程设备</div>
            <div style={{ color: "var(--text-muted)", maxWidth: 400, fontSize: 12.5 }}>
              {hasServer
                ? "在目标电脑「本机被控」生成 6 位配对码后即可一键配对直连。"
                : isDevInstance
                  ? "局域网内可用 IP 地址连接 Windows、Linux 远程桌面或 macOS QuickView。"
                  : "局域网 RDP 可直接使用 IP 地址连接。使用设备 ID 时，请先配置中继服务器。"}
            </div>
            <div style={{ display: "flex", gap: 8, marginTop: 6 }}>
              {hasServer ? (
                <button className="btn btn-primary" onClick={onAddDevice}>
                  <Plus size={14} />
                  添加设备
                </button>
              ) : (
                <>
                  <button className="btn btn-primary" onClick={onAddLan}>
                    <Plus size={14} /> 添加局域网设备
                  </button>
                  <button className="btn" onClick={onOpenSettingsTab}>
                    配置服务器
                  </button>
                </>
              )}
            </div>
          </div>
        ) : filtered.length === 0 ? (
          <div style={{ padding: "36px 20px", textAlign: "center", color: "var(--text-muted)" }}>
            没有符合当前筛选条件的设备
          </div>
        ) : (
          <div>
            <div className="table-head">
              <span>设备</span>
              <span>画面 / 模式</span>
              <span>状态</span>
              <span style={{ textAlign: "right" }}>操作</span>
            </div>

            {showGroupedSections
              ? groupedSections.map((sec) => {
                  const isCollapsed = Boolean(collapsedGroups[sec.key]);
                  const secOnline = sec.items.filter((d) => knownOnline(d, snap)).length;
                  return (
                    <div key={sec.key}>
                      <button
                        type="button"
                        className="group-section-head"
                        onClick={() =>
                          setCollapsedGroups((prev) => ({
                            ...prev,
                            [sec.key]: !prev[sec.key],
                          }))
                        }
                      >
                        <span className="group-section-left">
                          {isCollapsed ? <ChevronRight size={14} /> : <ChevronDown size={14} />}
                          <span>{sec.label}</span>
                          <span
                            className="pill pill-gray tabular"
                            style={{ padding: "1px 7px", fontSize: 10.5 }}
                          >
                            {sec.items.length}
                          </span>
                        </span>
                        <span style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                          {secOnline} 台在线
                        </span>
                      </button>
                      {!isCollapsed && sec.items.map(renderDeviceRow)}
                    </div>
                  );
                })
              : filtered.map(renderDeviceRow)}
          </div>
        )}
      </div>
    </div>
  );
}
