import { invoke } from "@tauri-apps/api/core";
import { ChevronLeft, ChevronRight, LayoutGrid, Monitor, Plus, X } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState, type PointerEvent } from "react";
import { MacIcon } from "../components/MacIcon";
import type { Props } from "./bridge";

export interface Anchor { index: number; x: number; y: number }

export function ScreenTabs({ state, send, openMenu }: Props & { openMenu: (anchor: Anchor) => void }) {
  const list = useRef<HTMLDivElement>(null);
  const start = useRef<Anchor | null>(null);
  const [moving, setMoving] = useState<number | null>(null);
  const [edges, setEdges] = useState({ left: false, right: false });
  const dragged = state.dragging ?? moving;
  const order = state.tabs.map(t => t.index).join(",");
  function clear() { start.current = null; setMoving(null); }

  // 原生面板接管后，松手消息不会再经过网页。
  useEffect(() => {
    if (state.dragging !== null || (moving !== null && !state.tabs.some(tab => tab.index === moving))) clear();
  }, [state.dragging, state.tabs, moving]);

  useEffect(() => {
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") clear(); };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);

  useLayoutEffect(() => {
    const rail = list.current!;
    let last = -1;
    function report() {
      const left = Math.round(rail.scrollLeft);
      setEdges({ left: left > 0, right: left + rail.clientWidth < rail.scrollWidth - 1 });
      if (left === last) return;
      last = left;
      // 更新目标窗口的插入位置，不覆盖拖动或切换标签的命令响应。
      void invoke("workspace_lab", { action: "scroll", data: { left } }).catch(() => { last = -1; });
    }
    function reveal() {
      const active = rail.querySelector<HTMLElement>('[aria-selected="true"]')?.parentElement;
      if (active) {
        const end = active.offsetLeft + active.offsetWidth;
        if (active.offsetLeft < rail.scrollLeft + 18) rail.scrollLeft = active.offsetLeft - 18;
        else if (end > rail.scrollLeft + rail.clientWidth - 18) rail.scrollLeft = end - rail.clientWidth + 18;
      }
      report();
    }
    const observer = new ResizeObserver(reveal);
    observer.observe(rail);
    rail.addEventListener("scroll", report);
    reveal();
    return () => { observer.disconnect(); rail.removeEventListener("scroll", report); };
  }, [state.active, order]);

  function moved(e: PointerEvent) {
    const p = start.current;
    return p && Math.hypot(e.screenX - p.x, e.screenY - p.y) >= 7;
  }

  function finish(e: PointerEvent) {
    if (!start.current || e.button !== 0) return;
    const { index } = start.current;
    if (moving !== null || moved(e)) {
      send("drop", { index, x: Math.round(e.screenX * devicePixelRatio), y: Math.round(e.screenY * devicePixelRatio) });
    } else send("select", { index });
    clear();
  }

  function scroll(direction: number) {
    list.current?.scrollBy({ left: direction * 128 });
  }

  return <>
    <div className="lab-rail">
      <div className="top-nav lab-tabs" role="tablist" aria-label="远程屏幕" ref={list}
        onWheel={e => { if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) scroll(Math.sign(e.deltaY)); }}>
        {state.tabs.map(({ index, title, device, screen, start: blank, closable, offline, quickView, isMac }, pos) => {
          const closeLabel = blank ? "关闭新标签页" : "断开 " + device;
          const hint = state.dropSlot != null ? "松开插入 · Esc 取消" : "拖出拆窗 · 拖入合并 · Esc 取消";
          return <div key={index} className="lab-slot" role="presentation"
            onMouseDown={e => { if (e.button === 1) e.preventDefault(); }}
            onAuxClick={e => { if (e.button === 1 && closable) send("closeTab", { index }); }}
            onContextMenu={e => {
              e.preventDefault();
              openMenu({ index, x: e.clientX, y: e.clientY });
            }}>
            {state.dropSlot === pos && <span className="lab-insert" />}
            {pos === state.tabs.length - 1 && state.dropSlot === pos + 1 && <span className="lab-insert end" />}
            <button type="button" role="tab" aria-selected={state.active === index} aria-label={title}
              className={"top-nav-btn" + (state.active === index ? " active" : "") + (index === dragged ? " moving" : "")}
              title={title + (quickView ? (isMac ? " · macOS QuickView" : " · Windows QuickView") : "") + " · 拖动可排序或移至其他窗口"}
              onPointerDown={e => {
                if (e.button !== 0) return;
                setMoving(null);
                e.currentTarget.setPointerCapture(e.pointerId);
                start.current = { index, x: e.screenX, y: e.screenY };
              }}
              onPointerMove={e => { if (moving === null && moved(e)) { setMoving(index); send("capture", { index }); } }}
              onPointerUp={finish} onLostPointerCapture={clear} onPointerCancel={clear}
              onClick={e => { if (!e.detail) send("select", { index }); }}>
              <span className="lab-icon">{blank ? <LayoutGrid size={16} /> :
                <>{quickView && isMac ? <MacIcon /> : <Monitor size={16} />}<span className={"nav-live-dot" + (offline ? " offline" : "")} /></>}</span>
              <span className="lab-title">{dragged === index ? hint : blank ? "新标签页" : device}</span>
              {!blank && !closable && dragged !== index && <span className="lab-screen">屏幕 {screen}</span>}
            </button>
            {closable && <button type="button" className="lab-tab-close" aria-label={closeLabel}
              title={closeLabel} onClick={() => send("closeTab", { index })}><X size={13} /></button>}
          </div>;
        })}
      </div>
      {edges.left && <button type="button" className="lab-scroll left" aria-label="向左滚动标签" onClick={() => scroll(-1)}><ChevronLeft size={14} /></button>}
      {edges.right && <button type="button" className="lab-scroll right" aria-label="向右滚动标签" onClick={() => scroll(1)}><ChevronRight size={14} /></button>}
    </div>
    <button type="button" className="lab-add" title="新建标签页" aria-label="新建标签页"
      onClick={() => send("new")}><Plus size={17} /></button>
  </>;
}
