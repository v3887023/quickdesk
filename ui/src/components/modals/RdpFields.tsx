import type { DeviceConfig, RdpClient } from "../../types";
import { dualPresets, isDual } from "../../rdp";

export function initialRdp(device: DeviceConfig | null, lan: boolean, preferredClient?: RdpClient) {
  const client = device ? device.rdp_client ?? "mstsc" : preferredClient ?? (lan ? "quickrdp" : "mstsc");
  return {
    client,
    username: device?.rdp_username ?? "",
    domain: device?.rdp_domain ?? "",
    preset: device?.rdp_preset ?? (lan ? "1080p_window" : "2k_fullscreen"),
    width: String(device && device.rdp_width >= 640 ? device.rdp_width : 3840),
    height: String(device && device.rdp_height >= 480 ? device.rdp_height : 2160),
    fullscreen: device?.rdp_fullscreen ?? true,
  };
}

type RdpForm = ReturnType<typeof initialRdp>;

interface Props {
  value: RdpForm;
  onChange: (value: RdpForm) => void;
}

export function RdpFields({ value, onChange }: Props) {
  const update = (patch: Partial<RdpForm>) => onChange({ ...value, ...patch });
  const quick = value.client === "quickrdp";
  return (
    <>
      <div className="field-row">
        <label className="field">
          <span className="field-label">默认 RDP 客户端</span>
          <select className="select" value={value.client}
            onChange={e => {
              const client = e.target.value as RdpClient;
              const multi = value.preset === "multimon" || isDual(value.preset);
              update({ client, preset: multi ? (client === "quickrdp" ? "dual_1080p_window" : "multimon") : value.preset });
            }}>
            <option value="mstsc">系统远程桌面 (mstsc)</option>
            <option value="quickrdp">QuickRDP</option>
          </select>
        </label>
        <label className="field">
          <span className="field-label">画面与分辨率</span>
          <select className="select" value={value.preset} onChange={e => update({ preset: e.target.value })}>
            <option value="fullscreen_auto">自适应全屏</option>
            {quick ? dualPresets.map(p => (
              <option key={p.key} value={p.key}>{p.title}（两个标签页）</option>
            )) : <option value="multimon">多屏全屏 (mstsc)</option>}
            <option value="4k_fullscreen">4K 全屏 (3840×2160)</option>
            <option value="2k_fullscreen">2K 全屏 (2560×1440)</option>
            <option value="2k_window">2K 窗口 (2560×1440)</option>
            <option value="1080p_fullscreen">1080P 全屏 (1920×1080)</option>
            <option value="1080p_window">1080P 窗口 (1920×1080)</option>
            <option value="custom">自定义宽高</option>
          </select>
        </label>
      </div>
      {value.preset === "custom" && (
        <div className="res-custom-row">
          <input className="input mono" aria-label="宽度" value={value.width}
            onChange={e => update({ width: e.target.value.replace(/\D/g, "") })} placeholder="宽" />
          <span>×</span>
          <input className="input mono" aria-label="高度" value={value.height}
            onChange={e => update({ height: e.target.value.replace(/\D/g, "") })} placeholder="高" />
          <label className="check-row rdp-fullscreen">
            <input type="checkbox" checked={value.fullscreen}
              onChange={e => update({ fullscreen: e.target.checked })} />全屏
          </label>
        </div>
      )}
      {quick && (
        <div className="field-row">
          <label className="field">
            <span className="field-label">用户名（可选）</span>
            <input className="input" value={value.username} placeholder="连接时可填写" autoComplete="off"
              onChange={e => update({ username: e.target.value })} />
          </label>
          <label className="field">
            <span className="field-label">域（可选）</span>
            <input className="input" value={value.domain} placeholder="本地账号留空" autoComplete="off"
              onChange={e => update({ domain: e.target.value })} />
          </label>
        </div>
      )}
    </>
  );
}
