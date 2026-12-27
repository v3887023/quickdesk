import { useEffect, useRef, useState, type FormEvent } from "react";
import { ArrowRight, KeyRound, Monitor, ShieldAlert, X } from "lucide-react";
import { api, isDevInstance, maskId, presetLabel, supportsRememberRdp } from "../../api";
import { isDual, isLan } from "../../rdp";
import type { DeviceConfig, SavedRdpAccount, TakeoverPrompt } from "../../types";

interface Props {
  device: DeviceConfig;
  takeover?: TakeoverPrompt;
  onClose: () => void;
}

export function RdpLoginModal({ device, onClose, takeover }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const password = useRef<HTMLInputElement>(null);
  const [username, setUsername] = useState(takeover?.username ?? device.rdp_username ?? "");
  const [domain, setDomain] = useState(takeover?.domain ?? device.rdp_domain ?? "");
  const [clipboard, setClipboard] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [hasInput, setHasInput] = useState(false);
  const [remember, setRemember] = useState(false);
  const [saved, setSaved] = useState<SavedRdpAccount | null>(null);
  const changedAccount = useRef(false);
  const matchingSaved = !!saved && saved.username === username.trim() && saved.domain === domain.trim();
  const usingSaved = matchingSaved && !hasInput;
  const clearPassword = () => {
    if (password.current) password.current.value = "";
    setHasInput(false);
  };
  const target = isLan(device)
    ? device.peer_id + ":" + device.remote_port
    : "设备 " + maskId(device.peer_id) + " · 端口 " + device.remote_port;

  useEffect(() => {
    const panel = dialog.current!;
    panel.showModal();
    if (takeover) panel.querySelector<HTMLButtonElement>(".modal-foot .btn:not(.btn-primary)")?.focus();
    else panel.querySelector<HTMLInputElement>(device.rdp_username ? "#rdp-secret" : "#rdp-user")?.focus();
    const clear = () => {
      if (document.hidden) clearPassword();
    };
    document.addEventListener("visibilitychange", clear);
    return () => {
      document.removeEventListener("visibilitychange", clear);
      panel.close();
    };
  }, [device.rdp_username, takeover?.id]);

  useEffect(() => {
    if (!supportsRememberRdp) return;
    let disposed = false;
    api.savedRdpAccount(device.id).then(account => {
      if (disposed || !account) return;
      setSaved(account);
      if (!takeover && !changedAccount.current) {
        setUsername(account.username);
        setDomain(account.domain);
      }
    }).catch(() => {});
    return () => { disposed = true; };
  }, [device.id, takeover?.id]);

  const forget = async () => {
    setBusy(true);
    try {
      await api.forgetRdpPassword(device.id);
      setSaved(null);
      setRemember(false);
      setError("");
      clearPassword();
    } catch {
      setError("无法移除已保存的密码，请重试。");
    } finally {
      setBusy(false);
    }
  };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    const entered = password.current?.value ?? "";
    const useSaved = matchingSaved && !entered;
    if (busy || !username.trim() || (!entered && !useSaved)) return;
    setBusy(true);
    setError("");
    try {
      const credentials = {
        client: "quickrdp" as const,
        username: username.trim(),
        domain: domain.trim(),
        password: entered || undefined,
        remember_password: !!entered && remember,
        use_saved_password: useSaved,
        clipboard: isDevInstance && clipboard,
      };
      const request = takeover ? api.answerTakeover(takeover.id, credentials) : api.connectDevice(device.id, credentials);
      clearPassword();
      await request;
      if (!takeover) onClose();
    } catch {
      // Never echo an IPC exception that might include a serialized argument.
      clearPassword();
      setBusy(false);
      setError("无法发起连接，请检查设备配置后重试。");
      password.current?.focus();
    }
  };

  return (
    <dialog
      ref={dialog}
      className="modal-card rdp-login"
      aria-labelledby="rdp-login-title"
      onCancel={(e) => { e.preventDefault(); if (!busy) onClose(); }}
    >
      <form autoComplete="off" onSubmit={submit}>
        <div className="modal-head">
          <span id="rdp-login-title">{takeover ? "原主控已断开，是否接管桌面？" : isDual(device.rdp_preset) ? "登录 QuickRDP · 双屏标签" : "登录 QuickRDP"}</span>
          <button type="button" className="icon-mini-btn" aria-label="关闭" disabled={busy} onClick={onClose}>
            <X size={15} />
          </button>
        </div>
        <div className="modal-body">
          <div className="rdp-target">
            <span className="os-tile connected"><Monitor size={18} /></span>
            <div className="rdp-target-info">
              <strong title={device.name}>{device.name}</strong>
              <span className="mono">{target}</span>
            </div>
            <span className="pill pill-gray">{presetLabel(device)}</span>
          </div>
          {device.os === "linux" && (
            <div className="rdp-tip">如使用 GNOME 桌面共享，请填写远程桌面设置中的专用用户名和密码，域留空。</div>
          )}
          {takeover && (
            <div className="rdp-tip">
              将以 <strong>{domain ? domain + "\\" : ""}{username}</strong> 重新登录原来的 Windows 会话。
              {matchingSaved ? "已保存此账号的密码，确认即可接管。" : "请输入此账号的密码。"}
            </div>
          )}
          {!takeover && <div className="field-row">
            <label className="field">
              <span className="field-label">用户名</span>
              <input id="rdp-user" className="input" required value={username} autoComplete="off"
                placeholder={device.os === "linux" ? "远程桌面用户名" : "远程电脑的登录账号"} onChange={e => { changedAccount.current = true; setUsername(e.target.value); }} />
            </label>
            <label className="field">
              <span className="field-label">域（可选）</span>
              <input className="input" value={domain} autoComplete="off"
                placeholder="本地账号留空" onChange={e => { changedAccount.current = true; setDomain(e.target.value); }} />
            </label>
          </div>}
          {(!takeover || !matchingSaved) && <label className="field">
            <span className="field-label">远程登录密码</span>
            <input id="rdp-secret" ref={password} type="password" className="input" autoComplete="off"
              required={!matchingSaved} data-saved={usingSaved || undefined}
              onInput={e => setHasInput(e.currentTarget.value !== "")}
              placeholder={usingSaved ? "••••••••" : "输入远程登录密码"} />
          </label>}
          {supportsRememberRdp && (!takeover || !matchingSaved) && <div className="setting-row">
            <label className="rdp-remember">
              <input type="checkbox" checked={usingSaved || remember} disabled={busy || usingSaved}
                onChange={e => setRemember(e.target.checked)} /> {usingSaved ? "已记住密码" : matchingSaved ? "记住新密码" : "记住密码"}
            </label>
            {saved && <button type="button" className="btn btn-sm" disabled={busy} onClick={forget}>
              忘记已保存的密码
            </button>}
          </div>}
          {isDevInstance && <button type="button" role="switch" aria-checked={clipboard}
            className="rdp-share" onClick={() => setClipboard(value => !value)}>
            <span>双向剪贴板<small>仅本次连接 · 前台共享文字、图片和文件</small></span>
            <span className={`switch ${clipboard ? "on" : ""}`}><span className="switch-thumb" /></span>
          </button>}
          <div className="rdp-notice">
            <ShieldAlert size={15} />
            <span>首次连接请核对远端 RDP 证书指纹。证书变化时 QuickRDP 会停止连接。</span>
          </div>
          {error && <div role="alert" className="rdp-error">{error}</div>}
        </div>
        <div className="modal-foot">
          <span className="rdp-footnote"><KeyRound size={13} />{usingSaved || remember ? "Windows 凭据管理器" : "仅本次登录"}</span>
          <button type="button" className="btn" onClick={onClose} disabled={busy}>取消</button>
          <button type="submit" className="btn btn-primary" disabled={busy || !username.trim()}>
            {busy ? "正在连接…" : takeover ? "接管桌面" : "连接"} <ArrowRight size={14} />
          </button>
        </div>
      </form>
    </dialog>
  );
}
