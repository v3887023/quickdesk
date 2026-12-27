import { useState, type KeyboardEvent } from "react";
import { Keyboard, RotateCcw, X } from "lucide-react";
import { api } from "../api";
import { chord, commands, conflict, defaults, formatKeys, numberModifiers, type ActionId, type Bindings } from "./shortcuts";
import "./shortcuts.css";

export function ShortcutSettings({ bindings }: { bindings: Bindings | null | undefined }) {
  const saved = bindings ?? defaults;
  const [draft, setDraft] = useState(saved);
  const [recording, setRecording] = useState<ActionId | null>(null);
  const [invalid, setInvalid] = useState(false);
  const [saving, setSaving] = useState(false);
  const [result, setResult] = useState<{ error: boolean; text: string }>();
  const duplicate = conflict(draft);
  const error = invalid ? "此组合不可用。请按下支持的快捷键，或按 Esc 取消录入。" :
    duplicate?.message ?? (result?.error ? result.text : "");
  const dirty = Object.keys(saved).some(key => draft[key as keyof Bindings] !== saved[key as keyof Bindings]);

  function record(id: ActionId | null) {
    setRecording(id);
    setInvalid(false);
  }

  function change(id: keyof Bindings, value: string) {
    record(null);
    setResult(undefined);
    setDraft(current => ({ ...current, [id]: value }));
  }

  function handleKey(e: KeyboardEvent<HTMLFormElement>) {
    if (!recording || e.key === "Tab") return;
    e.preventDefault();
    e.stopPropagation();
    if (e.repeat || ["Control", "Alt", "Shift"].includes(e.key)) return;
    if (e.key === "Escape") return record(null);
    if (e.key === "Backspace" || (e.key === "Delete" && !e.ctrlKey && !e.altKey && !e.shiftKey)) return change(recording, "");
    const value = chord(e.nativeEvent);
    if (value) change(recording, value);
    else setInvalid(true);
  }

  async function save() {
    if (duplicate || recording || saving || !dirty) return;
    setSaving(true);
    try {
      await api.setWorkspaceShortcuts(JSON.stringify(draft));
      setResult({ error: false, text: "已保存，对当前 QuickRDP 窗口生效。" });
    } catch (error) {
      setResult({ error: true, text: String(error) });
    } finally {
      setSaving(false);
    }
  }

  return <form className="card shortcut-settings" aria-label="快捷键设置" onKeyDown={handleKey}
    onSubmit={e => { e.preventDefault(); void save(); }}>
    <div className="card-header">
      <div className="card-title-row"><Keyboard size={15} />快捷键</div>
    </div>
    <div className="card-body">
      <div className="rdp-tip">点击按键框录入，点 × 禁用。仅在 QuickRDP 工作区获得焦点时触发。</div>
      {commands.map(({ id, label }) => {
        const value = draft[id];
        const listening = recording === id;
        return <div className="lab-binding" key={id}>
          <span>{label}</span>
          <button type="button" className="input lab-record" aria-label={label + "快捷键"}
            aria-pressed={listening} aria-invalid={duplicate?.value === value || (listening && invalid)}
            title={"点击设置「" + label + "」"} disabled={saving}
            onClick={() => record(listening ? null : id)} onBlur={() => record(null)}>
            {listening ? "请按下快捷键…" : value ? formatKeys(value) : <span>已禁用</span>}
          </button>
          <button type="button" className="icon-mini-btn" disabled={!value || saving} title="禁用快捷键"
            aria-label={"禁用「" + label + "」快捷键"} onClick={() => change(id, "")}><X size={14} /></button>
        </div>;
      })}
      <label className="lab-binding">
        <span>切换到第 1–9 个标签页</span>
        <select className="select" value={draft.number} disabled={saving} onChange={e => change("number", e.target.value)}>
          <option value="">已禁用</option>
          {numberModifiers.map(mod => <option key={mod} value={mod}>{mod}+1–9</option>)}
        </select>
      </label>
      <div className="lab-key-help rdp-tip">
        支持 F1–F12，或按 Ctrl、Alt、Shift 和字母、数字、方向键等组合，例如 Ctrl+Alt+F。
      </div>
      <div className="lab-key-status rdp-tip" role="status">
        {error ? <span className="rdp-error">{error}</span> : recording ?
          "按 Esc 取消录入，按退格键禁用。" : result?.text}
      </div>
      <div className="shortcut-settings-actions">
        <button type="button" className="btn" disabled={saving} onClick={() => {
          record(null);
          setResult(undefined);
          setDraft(defaults);
        }}><RotateCcw size={14} />恢复默认</button>
        <button type="submit" className="btn btn-primary" disabled={!!duplicate || !!recording || !dirty || saving}>保存</button>
      </div>
    </div>
  </form>;
}
