import { useEffect, useState } from "react";
import { AppWindow, ArrowRight, Check, EyeOff, KeyRound, Maximize, Minimize, Minus, MonitorCog, Monitor, MousePointer2, Power, Square, X } from "lucide-react";
import { isDevInstance } from "../api";
import { useWorkspace, useCutout, type Props, type WorkspaceTab } from "./bridge";
import { DisplaySettings } from "./DisplaySettings";
import { formatKeys, matchShortcut } from "./shortcuts";
import { ScreenTabs, type Anchor } from "./ScreenTabs";
import { TransferStrip } from "./TransferStrip";
import "./workspace.css";

function NewTab({ send, state }: Props) {
  return <section className="lab-start">
    <div className="lab-start-icon"><Monitor size={28} strokeWidth={1.6} /></div>
    <h1>连接远程桌面</h1>
    <p>从设备列表使用 QuickRDP 或 QuickView 连接，远程桌面将在这里打开。</p>
    <button className="btn btn-primary" onClick={() => send("devices", { index: state.active })}>
      打开设备列表 <ArrowRight size={15} />
    </button>
  </section>;
}

const cursorLabels = ["Mac 指针", "大号 Mac 指针", "Windows 箭头"];
const bitrateOptions = [
  { kbps: 0, label: "画质 · 自动（推荐）" },
  { kbps: 4000, label: "省流 · 4 Mbps" },
  { kbps: 8000, label: "均衡 · 8 Mbps" },
  { kbps: 14000, label: "高清 · 14 Mbps" },
  { kbps: 24000, label: "原画 · 24 Mbps" },
];

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes}B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)}KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)}MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)}GB`;
}

function formatRate(bps: number): string {
  if (bps < 1024) return `${bps}B/s`;
  if (bps < 1024 * 1024) return `${(bps / 1024).toFixed(0)}KB/s`;
  return `${(bps / (1024 * 1024)).toFixed(1)}MB/s`;
}

function TabMenu({ state, send, anchor, tab }: Props & { anchor: Anchor; tab: WorkspaceTab }) {
  const { index, start, device } = tab;
  const label = start ? "新标签页" : device;
  return <div data-lab-overlay className="dropdown-menu lab-menu" role="menu" aria-label={label}
    style={{ left: `clamp(4px, ${anchor.x}px, 100vw - 196px)`, top: Math.max(45, anchor.y) }}>
    <div className="lab-menu-title" title={label}>{label}</div>
    {start ?
      <button className="dropdown-item" autoFocus onClick={() => send("devices", { index })}><Monitor size={15} />打开设备列表</button> :
      tab.quickView ? <>
        {bitrateOptions.map(opt => {
          const selected = (tab.bitrateKbps ?? 0) === opt.kbps;
          return <button key={opt.kbps} className="dropdown-item" role="menuitemradio" aria-checked={selected}
            autoFocus={selected} disabled={!!state.retry} onClick={() => send("setBitrate", { index, kbps: opt.kbps })}>
            <Check size={15} visibility={selected ? "visible" : "hidden"} />{opt.label}
          </button>;
        })}
        <div className="dropdown-sep" />
        {cursorLabels.map((name, style) => {
          const selected = (tab.cursorStyle ?? 0) === style;
          return <button key={style} className="dropdown-item" role="menuitemradio" aria-checked={selected}
            disabled={!!state.retry} onClick={() => send("macCursor", { index, style })}>
            <Check size={15} visibility={selected ? "visible" : "hidden"} />{name}
          </button>;
        })}
        <div className="dropdown-sep" />
        {!tab.isMac && <>
          <button className="dropdown-item" role="menuitemcheckbox" aria-checked={!!tab.privacyScreen}
            disabled={!!state.retry} onClick={() => send("togglePrivacy", { index })}>
            <EyeOff size={15} />隐私屏（本机黑屏）
            <Check size={14} style={{ marginLeft: "auto" }} visibility={tab.privacyScreen ? "visible" : "hidden"} />
          </button>
          <button className="dropdown-item" disabled={!!state.retry} onClick={() => send("sendSas", { index })}>
            <KeyRound size={15} />发送 Ctrl+Alt+Del
          </button>
        </>}
      </> :
      <button className="dropdown-item" autoFocus disabled={!state.layout || !!state.retry} onClick={() => send("settings", { index })}><MonitorCog size={15} />显示设置</button>}
    {state.tabs.length > 1 && <button className="dropdown-item" onClick={() => send("detach", { index })}><AppWindow size={15} />移至新窗口</button>}
    <button className="dropdown-item" onClick={() => send("fullscreen")}>
      <Maximize size={15} />{state.fullscreen ? "退出全屏" : "全屏"}
      {state.bindings.fullscreen && <span className="kbd-hint" title={state.bindings.fullscreen}>{formatKeys(state.bindings.fullscreen)}</span>}
    </button>
    <div className="dropdown-sep" />
    {start ?
      <button className="dropdown-item" onClick={() => send("closeTab", { index })}><X size={15} />关闭标签页</button> :
      <button className="dropdown-item danger" title={"断开 " + device} onClick={() => send("disconnect", { index })}>
        <Power size={15} />{tab.closable ? "断开连接" : "断开该设备所有屏幕"}
      </button>}
  </div>;
}

export function Workspace() {
  const { state, failed, send } = useWorkspace();
  const [anchor, setAnchor] = useState<Anchor>({ index: 0, x: 10, y: 46 });
  useCutout(state?.overlay, state?.active);
  useEffect(() => {
    function handleKey(e: KeyboardEvent) {
      if (!state || e.defaultPrevented) return;
      if (state.overlay !== "none") {
        if (e.key === "Escape" && !e.repeat) send("dismiss");
        if (e.key === "F11") e.preventDefault();
        return;
      }
      const code = matchShortcut(e, state.bindings);
      if (!code) return;
      e.preventDefault();
      if (!e.repeat && state.dragging === null) send("shortcut", { code });
    }
    window.addEventListener("keydown", handleKey);
    return () => window.removeEventListener("keydown", handleKey);
  }, [send, state]);

  if (!state) return failed ? <button className="btn" onClick={() => send("ready")}>重新载入工作区</button> : null;
  const tab = state.tabs.find(item => item.index === state.active);
  const openMenu = (point: Anchor) => {
    setAnchor(point);
    send("menu", { index: point.index });
  };
  const full = state.fullscreen ? "退出全屏" : "全屏";
  const fullHint = state.bindings.fullscreen ? full + " (" + formatKeys(state.bindings.fullscreen) + ")" : full;
  const FullIcon = state.fullscreen ? Minimize : Maximize;
  return <main className="lab-root" onContextMenu={e => { if (!(e.target instanceof HTMLInputElement)) e.preventDefault(); }}>
    <header className={`topbar lab-bar${state.fullscreen ? " lab-bar-fullscreen" : ""}`}
      ref={element => { if (element) element.inert = state.fullscreen && !state.bar; }}
      style={state.fullscreen ? { transform: `translateY(${(state.barFraction - 1) * 100}%)` } : undefined}>
      <ScreenTabs state={state} send={send} openMenu={openMenu} />
      <div className="lab-toolbar">
        <div className="lab-grip" onMouseDown={e => {
          if (!e.button && !state.fullscreen) send(e.detail === 2 ? "maximize" : "drag");
        }} onContextMenu={e => {
          if (tab?.quickView) openMenu({ index: tab.index, x: e.clientX, y: e.clientY });
        }}>
          {failed ? <span className="pill pill-rose">窗口操作失败</span> :
            isDevInstance && <span className="lab-badge">DEV</span>}
        </div>
        {tab && !tab.start && !tab.quickView && !state.retry && <TransferStrip state={state} send={send} />}
        {tab?.quickView && !state.retry && state.stats && state.stats.clip_state === "recv" && (state.stats.clip_total ?? 0) > 0 && (
          <span className="pill" style={{ marginRight: 6 }}>
            传文件 {formatBytes(state.stats.clip_received ?? 0)}/{formatBytes(state.stats.clip_total ?? 0)}
          </span>
        )}
        {tab?.quickView && !state.retry && state.stats && state.stats.clip_state === "ready" && (
          <span className="pill" style={{ marginRight: 6, color: "#4ade80" }}>
            文件已就绪 · 可粘贴
          </span>
        )}
        {tab?.quickView && !state.retry && state.stats && state.stats.width > 0 && (
          <div
            className="lab-stats tabular"
            style={{ cursor: "pointer" }}
            onClick={e => openMenu({ index: tab.index, x: e.currentTarget.getBoundingClientRect().right - 192, y: 46 })}
            title={`点击切换画质 · 路径: ${state.stats.path || "H.264"} · 解码延迟: ${state.stats.lag_ms.toFixed(1)}ms · 丢帧: ${state.stats.gaps} · 上行: ${formatBytes(state.stats.tx_bytes)}`}
          >
            {state.stats.route} · {state.stats.width}×{state.stats.height} · {Math.round(state.stats.fps)}fps · ↓{formatBytes(state.stats.rx_bytes)} · {formatRate(state.stats.rx_bps)}
          </div>
        )}
        <div className="lab-tools">
          {tab?.quickView ?
            <button title="画质与控制选项" aria-label="画质与控制选项" aria-haspopup="menu" disabled={!!state.retry}
              onClick={e => openMenu({ index: tab.index, x: e.currentTarget.getBoundingClientRect().right - 192, y: 46 })}>
              <MousePointer2 size={18} />
            </button> :
            <button title="显示设置" aria-label="显示设置" disabled={!tab || tab.start || !state.layout || !!state.retry}
              onClick={() => send("settings", { index: state.active })}><MonitorCog size={18} /></button>}
          <button title={fullHint} aria-label={full} onClick={() => send("fullscreen")}><FullIcon size={17} /></button>
        </div>
        <div className="win-controls">
          <button className="win-btn" title="最小化" onClick={() => send("minimize")}><Minus size={14} /></button>
          <button className="win-btn" title="最大化或还原" onClick={() => send(state.fullscreen ? "fullscreen" : "maximize")}><Square size={12} /></button>
          <button className="win-btn close" title="关闭窗口" onClick={() => send("close")}><X size={15} /></button>
        </div>
      </div>
    </header>
    {tab?.start && <NewTab state={state} send={send} />}
    {tab && state.retry && <section className="lab-start" role="status">
      <div className="lab-start-icon"><Monitor size={28} /></div>
      <h1>网络中断，正在重连 {state.retry[0]}/{state.retry[1]}</h1>
      <p>{state.device} · 将恢复原来的屏幕布局</p>
      <button className="btn" onClick={() => send("cancelRetry", { index: tab.index })}>取消重连并断开此设备</button>
    </section>}
    {state.overlay !== "none" && <div className="lab-overlay" onMouseDown={e => {
      if (e.target === e.currentTarget) send("dismiss");
    }}>
      {state.overlay === "settings" && tab && !tab.start && !tab.quickView && state.layout &&
        <DisplaySettings key={tab.index} state={state} send={send} failed={failed} />}
      {state.overlay === "menu" && tab && tab.index === anchor.index &&
        <TabMenu key={tab.index} state={state} send={send} tab={tab} anchor={anchor} />}
    </div>}
  </main>;
}
