import { useEffect, useState } from "react";
import { Monitor, X } from "lucide-react";
import type { Props } from "./bridge";

interface Row { width: string; height: string; scale: string }
const sizes = ["1280x720", "1366x768", "1600x900", "1920x1080", "1920x1200", "2560x1440", "2560x1600", "3440x1440", "3840x2160"];
const scales = [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];

function parse(layout: string): Row[] {
  return layout.split(",").map(spec => {
    const [width, height, scale] = spec.split(/[x@]/);
    return { width, height, scale };
  });
}

function validate(rows: Row[]) {
  let width = 0, tallest = 0;
  for (const [i, row] of rows.entries()) {
    const prefix = `屏幕 ${i + 1} 的`;
    const w = Number(row.width), h = Number(row.height), s = Number(row.scale);
    if (!(w >= 640 && w <= 7680 && w % 2 === 0)) return prefix + "宽度应为 640 到 7680 之间的偶数。";
    if (!(h >= 480 && h <= 4320)) return prefix + "高度应为 480 到 4320 之间的整数。";
    if (!(s >= 100 && s <= 500)) return prefix + "缩放比例应为 100% 到 500% 之间的整数。";
    width += w;
    tallest = Math.max(tallest, h);
  }
  if (width > 16384) return "屏幕总宽度不能超过 16384 像素。";
  if (width * tallest > 32 * 1024 * 1024) return "合并后的桌面像素过多，请降低分辨率或减少屏幕。";
}

function ScreenRow({ index, row, change }: { index: number; row: Row; change: (patch: Partial<Row>) => void }) {
  const label = `屏幕 ${index + 1}`;
  function input(key: keyof Row, name: string) {
    return <input className="input" aria-label={label + " " + name} value={row[key]} inputMode="numeric"
      maxLength={key === "scale" ? 3 : 4} onFocus={e => e.target.select()}
      onChange={e => change({ [key]: e.target.value.replace(/\D/g, "") })} />;
  }

  return <div className="lab-row">
    <div>{label} {index === 0 && <span className="pill pill-indigo">主屏</span>}</div>
    <div className="lab-sizes">
      {input("width", "宽度")}<span>×</span>{input("height", "高度")}
      <select className="select" aria-label={label + " 常用分辨率"} value="" onChange={e => {
        const [width, height] = e.target.value.split("x");
        change({ width, height });
      }}>
        <option value="" disabled hidden>预设</option>
        {sizes.map(s => <option key={s} value={s}>{s.replace("x", " × ")}</option>)}
      </select>
    </div>
    <div className="lab-scale">
      <div className="lab-scale-value">{input("scale", "缩放百分比")}<span>%</span></div>
      <select className="select" aria-label={label + " 常用缩放比例"} value="" onChange={e => change({ scale: e.target.value })}>
        <option value="" disabled hidden>预设</option>
        {scales.map(s => <option value={s} key={s}>{s}%</option>)}
      </select>
    </div>
  </div>;
}

export function DisplaySettings({ state, send, failed }: Props & { failed: boolean }) {
  const [rows, setRows] = useState(() => parse(state.layout));
  const [count, setCount] = useState(rows.length);
  const [submitted, setSubmitted] = useState("");
  // A different window can also update this session. Preserve drafts across theme and focus changes.
  useEffect(() => {
    const confirmed = parse(state.layout);
    setRows(confirmed);
    setCount(confirmed.length);
  }, [state.layout]);
  const active = rows.slice(0, count);
  const layout = active.map(r => `${Number(r.width)}x${Number(r.height)}@${Number(r.scale)}`).join(",");
  const removed = state.layout.split(",").length - count;
  const invalid = validate(active);
  const error = invalid || (failed ? "操作失败，请重试。" : state.error);
  const disabled = !!invalid || state.busy || layout === state.layout;

  return <form data-lab-overlay className="modal-card device-editor lab-display" role="dialog" aria-modal="true" aria-label="显示设置"
    onSubmit={e => {
      e.preventDefault();
      if (!disabled) { setSubmitted(layout); send("apply", { index: state.active, layout }); }
    }}>
    <div className="modal-head">
      显示设置
      <button type="button" className="icon-mini-btn" aria-label="关闭" onClick={() => send("dismiss")}><X size={16} /></button>
    </div>
    <fieldset className="modal-body" disabled={state.busy}>
      <div className="rdp-target">
        <span className="os-tile connected"><Monitor size={18} /></span>
        <div className="rdp-target-info"><strong title={state.device}>{state.device}</strong><span>仅本次连接生效</span></div>
        <span className="field-label">屏幕数量</span>
        <div className="mode-tabs">
          {[1, 2, 3, 4].map(n => <button key={n} type="button" aria-pressed={n === count} autoFocus={n === count}
            className={"mode-tab" + (count === n ? " active" : "")}
            onClick={() => {
              if (rows.length < n) setRows([...rows, ...Array<Row>(n - rows.length).fill(rows[rows.length - 1])]);
              setCount(n);
            }}>{n}</button>)}
        </div>
      </div>
      <div className="lab-row field-label"><span>远端屏幕</span><span>分辨率（宽 × 高）</span><span>缩放比例</span></div>
      {active.map((row, index) => <ScreenRow key={index} index={index} row={row}
        change={patch => setRows(old => old.map((r, i) => i === index ? { ...r, ...patch } : r))} />)}
      <div className="rdp-tip" role="status">
        {state.busy ? "正在等待远端更新显示设置…" :
          error ? <span className="rdp-error">{error}</span> :
          removed > 0 ? <span style={{ color: "var(--pill-amber-fg)" }}>将从右侧移除 {removed} 块屏幕，远端窗口可能移动。</span> :
          submitted === state.layout && layout === submitted ? <span style={{ color: "var(--pill-green-fg)" }}>已更新屏幕布局。实际缩放以远端系统为准。</span> :
          "屏幕从左到右排列，实际缩放以远端系统为准。"}
      </div>
    </fieldset>
    <div className="modal-foot">
      <button type="button" className="btn" onClick={() => send("dismiss")}>关闭</button>
      <button type="submit" className="btn btn-primary" disabled={disabled}>{state.busy ? "应用中…" : "应用"}</button>
    </div>
  </form>;
}
