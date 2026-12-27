import { useEffect, useRef, useState, type FormEvent } from "react";
import { ArrowRight, KeyRound, Monitor, ShieldAlert, X } from "lucide-react";
import { api, isDevInstance, maskId, presetLabel } from "../../api";
import { isDual, isLan } from "../../rdp";
import type { DeviceConfig } from "../../types";

interface Props {
  device: DeviceConfig;
  onClose: () => void;
}

export function RdpLoginModal({ device, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const password = useRef<HTMLInputElement>(null);
  const [username, setUsername] = useState(device.rdp_username ?? "");
  const [domain, setDomain] = useState(device.rdp_domain ?? "");
  const [clipboard, setClipboard] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const target = isLan(device)
    ? device.peer_id + ":" + device.remote_port
    : "设备 " + maskId(device.peer_id) + " · 端口 " + device.remote_port;

  useEffect(() => {
    const panel = dialog.current!;
    panel.showModal();
    panel.querySelector<HTMLInputElement>(device.rdp_username ? "#rdp-secret" : "#rdp-user")?.focus();
    const clear = () => {
      if (document.hidden && password.current) password.current.value = "";
    };
    document.addEventListener("visibilitychange", clear);
    return () => {
      document.removeEventListener("visibilitychange", clear);
      panel.close();
    };
  }, [device.rdp_username]);

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (busy || !username.trim() || !password.current?.value) return;
    setBusy(true);
    setError(false);
    try {
      const request = api.connectDevice(device.id, {
        client: "quickrdp",
        username: username.trim(),
        domain: domain.trim(),
        password: password.current.value,
        clipboard: isDevInstance && clipboard,
      });
      password.current.value = "";
      await request;
      onClose();
    } catch {
      // Never echo an IPC exception that might include a serialized argument.
      if (password.current) password.current.value = "";
      setBusy(false);
      setError(true);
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
          <span id="rdp-login-title">登录 QuickRDP{isDual(device.rdp_preset) ? " · 双屏标签" : ""}</span>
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
          <div className="field-row">
            <label className="field">
              <span className="field-label">用户名</span>
              <input id="rdp-user" className="input" required value={username} autoComplete="off"
                placeholder={device.os === "linux" ? "远程桌面用户名" : "远程电脑的登录账号"} onChange={e => setUsername(e.target.value)} />
            </label>
            <label className="field">
              <span className="field-label">域（可选）</span>
              <input className="input" value={domain} autoComplete="off"
                placeholder="本地账号留空" onChange={e => setDomain(e.target.value)} />
            </label>
          </div>
          <label className="field">
            <span className="field-label">远程登录密码</span>
            <input id="rdp-secret" ref={password} type="password" className="input" autoComplete="off"
              required placeholder="仅用于本次连接，不保存" />
          </label>
          {isDevInstance && <button type="button" role="switch" aria-checked={clipboard}
            className="rdp-share" onClick={() => setClipboard(value => !value)}>
            <span>双向剪贴板<small>仅本次连接 · 前台共享文字、图片和文件</small></span>
            <span className={`switch ${clipboard ? "on" : ""}`}><span className="switch-thumb" /></span>
          </button>}
          <div className="rdp-notice">
            <ShieldAlert size={15} />
            <span>首次连接请核对远端 RDP 证书指纹。证书变化时 QuickRDP 会停止连接。</span>
          </div>
          {error && <div role="alert" className="rdp-error">无法发起连接，请检查设备配置后重试。</div>}
        </div>
        <div className="modal-foot">
          <span className="rdp-footnote"><KeyRound size={13} />仅本次登录</span>
          <button type="button" className="btn" onClick={onClose} disabled={busy}>取消</button>
          <button type="submit" className="btn btn-primary" disabled={busy || !username.trim()}>
            {busy ? "正在连接…" : "连接"} <ArrowRight size={14} />
          </button>
        </div>
      </form>
    </dialog>
  );
}
