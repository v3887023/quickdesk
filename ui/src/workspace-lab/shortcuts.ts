// 对应原生面板的动作码。空白页和本机工具栏获得焦点时由 WebView 处理。
export const commands = [
  { id: "fullscreen", code: 1, label: "切换全屏" },
  { id: "previous", code: 2, label: "上一个标签页" },
  { id: "next", code: 3, label: "下一个标签页" },
  { id: "window", code: 4, label: "下一个远控窗口" },
] as const;

export type ActionId = typeof commands[number]["id"];
export type Bindings = Record<ActionId | "number", string>;
export const defaults: Bindings = {
  fullscreen: "F11",
  previous: "Ctrl+Alt+PageUp",
  next: "Ctrl+Alt+PageDown",
  window: "Ctrl+Alt+F8",
  number: "Ctrl+Alt",
};

export const pairs = ["Ctrl+Alt", "Ctrl+Shift", "Alt+Shift"];

function modifiers(e: KeyboardEvent) {
  return [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift"].filter(Boolean).join("+");
}

export function chord(e: KeyboardEvent): string | undefined {
  if (e.metaKey || e.isComposing) return;
  const key = e.code || e.key;
  const mods = modifiers(e);
  const fn = /^F([1-9]|1[0-2])$/.test(key);
  if (fn && !mods) return key;
  if (pairs.includes(mods) && (fn || ["ArrowLeft", "ArrowRight", "PageUp", "PageDown"].includes(key))) {
    return mods + "+" + key;
  }
}

export function matchShortcut(e: KeyboardEvent, bindings: Bindings) {
  if (e.metaKey || e.isComposing) return;
  if (bindings.number && modifiers(e) === bindings.number && /^Digit[1-9]$/.test(e.code)) {
    return 10 + Number(e.code.slice(-1));
  }
  const key = chord(e);
  if (key) return commands.find(({ id }) => bindings[id] === key)?.code;
}

export function formatKeys(key: string) {
  return key.replace("ArrowLeft", "←").replace("ArrowRight", "→");
}

export function conflict(bindings: Bindings) {
  for (const a of commands) {
    const value = bindings[a.id];
    if (!value) continue;
    const b = commands.find(other => other.id !== a.id && bindings[other.id] === value);
    if (b) return { value, message: "「" + a.label + "」与「" + b.label + "」的快捷键重复，请修改其中一项。" };
  }
}
