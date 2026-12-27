import { useState, type KeyboardEvent } from "react";
import { RotateCcw, X } from "lucide-react";
import type { Props } from "./bridge";
import { chord, commands, conflict, defaults, formatKeys, pairs, type ActionId, type Bindings } from "./shortcuts";
import "./shortcuts.css";

export function ShortcutSettings({ state, send, failed }: Props & { failed: boolean }) {
  const [draft, setDraft] = useState(state.bindings);
  const [recording, setRecording] = useState<ActionId | null>(null);
  const [invalid, setInvalid] = useState(false);
  const duplicate = conflict(draft);
  const error = invalid ? "此组合不可用。请按下支持的快捷键，或按 Esc 取消录入。" :
    duplicate?.message ?? (failed ? "保存失败，请重试。" : "");

  function record(id: ActionId | null) {
    setRecording(id);
    setInvalid(false);
  }

  function change(id: keyof Bindings, value: string) {
    record(null);
    setDraft(current => ({ ...current, [id]: value }));
  }

  function handleKey(e: KeyboardEvent<HTMLFormElement>) {
    if (e.key === "Tab") {
      record(null);
      const controls = e.currentTarget.querySelectorAll<HTMLElement>("button:enabled, select:enabled");
      const first = controls[0], last = controls[controls.length - 1];
      if (e.shiftKey ? e.target === first : e.target === last) {
        e.preventDefault();
        (e.shiftKey ? last : first).focus();
      }
      return;
    }
    if (!recording) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.repeat || ["Control", "Alt", "Shift"].includes(e.key)) return;
    if (e.key === "Escape") return record(null);
    if (e.key === "Backspace" || e.key === "Delete") return change(recording, "");
    const value = chord(e.nativeEvent);
    if (value) change(recording, value);
    else setInvalid(true);
  }

  return <form data-lab-overlay className="modal-card device-editor lab-shortcuts" role="dialog"
    aria-modal="true" aria-label="快捷键设置" onKeyDown={handleKey} onSubmit={e => {
      e.preventDefault();
      if (!duplicate && !recording) send("saveShortcuts", { bindings: JSON.stringify(draft) });
    }}>
    <div className="modal-head">
      快捷键设置
      <button type="button" className="icon-mini-btn" aria-label="关闭" onClick={() => send("dismiss")}><X size={16} /></button>
    </div>
    <div className="modal-body">
      <div className="rdp-tip">点击按键框后按下新组合，点 × 禁用。保存后对所有远控窗口生效。</div>
      {commands.map(({ id, label }, i) => {
        const value = draft[id];
        const listening = recording === id;
        return <div className="lab-binding" key={id}>
          <span>{label}</span>
          <button type="button" className="input lab-record" aria-label={label + "快捷键"}
            aria-pressed={listening} aria-invalid={duplicate?.value === value || (listening && invalid)}
            title={"点击设置「" + label + "」"} autoFocus={i === 0}
            onClick={() => record(listening ? null : id)} onBlur={() => record(null)}>
            {listening ? "请按下快捷键…" : value ? formatKeys(value) : <span>已禁用</span>}
          </button>
          <button type="button" className="icon-mini-btn" disabled={!value} title="禁用快捷键"
            aria-label={"禁用「" + label + "」快捷键"} onClick={() => change(id, "")}><X size={14} /></button>
        </div>;
      })}
      <label className="lab-binding">
        <span>切换到第 1–9 个标签页</span>
        <select className="select" value={draft.number} onChange={e => change("number", e.target.value)}>
          <option value="">已禁用</option>
          {pairs.map(pair => <option key={pair} value={pair}>{pair}+1–9</option>)}
        </select>
      </label>
      <div className="lab-key-help rdp-tip">
        可单用 F1–F12，或将 Ctrl、Alt、Shift 中的两个键与 F1–F12、←、→、PageUp、PageDown 组合。
      </div>
    </div>
    <div className="lab-key-status rdp-tip" role="status">
      {error ? <span className="rdp-error">{error}</span> : recording ?
        "按 Esc 取消录入，按退格键禁用。" : "未绑定的按键可传给远端，系统保留键除外。"}
    </div>
    <div className="modal-foot">
      <button type="button" className="btn" onClick={() => { record(null); setDraft(defaults); }}><RotateCcw size={14} />恢复默认</button>
      <button type="button" className="btn" onClick={() => send("dismiss")}>取消</button>
      <button type="submit" className="btn btn-primary" disabled={!!duplicate || !!recording}>保存</button>
    </div>
  </form>;
}
