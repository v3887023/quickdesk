import { useState } from "react";
import { ChevronDown, ChevronRight, ClipboardPaste, X } from "lucide-react";
import { api, isDevInstance, supportsQuickView } from "../../api";
import type { DeviceConfig, RdpClient } from "../../types";
import { isLan, multimonNotice, validLanAddress } from "../../rdp";
import { initialRdp, RdpFields } from "./RdpFields";

function parsePairTokenInput(raw: string): { id: string; code: string } | null {
  const text = raw.trim();
  if (!text) return null;
  const qdMatch = text.match(/qd[-:\s]+(\d{6,12})[-:\s]+(\d{6})\b/i);
  if (qdMatch) {
    return { id: qdMatch[1], code: qdMatch[2] };
  }
  const plainMatch = text.match(/\b(\d{6,12})[-:\s]+(\d{6})\b/);
  if (plainMatch) {
    return { id: plainMatch[1], code: plainMatch[2] };
  }
  return null;
}

function SwitchRow({
  label,
  checked,
  onChange,
}: {
  label: string;
  checked: boolean;
  onChange: (next: boolean) => void;
}) {
  return (
    <div className="switch-row" onClick={() => onChange(!checked)}>
      <span>{label}</span>
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        className={`switch ${checked ? "on" : ""}`}
        onClick={(e) => {
          e.stopPropagation();
          onChange(!checked);
        }}
      >
        <span className="switch-thumb" />
      </button>
    </div>
  );
}

export function DeviceModal({
  editing,
  initialLan = false,
  defaultRdpClient,
  existingGroups,
  onClose,
  onToast,
}: {
  editing: DeviceConfig | null;
  initialLan?: boolean;
  defaultRdpClient?: RdpClient;
  existingGroups: string[];
  onClose: () => void;
  onToast: (kind: "info" | "success" | "warn" | "error", msg: string) => void;
}) {
  const groupChips = existingGroups.length > 0 ? existingGroups : ["公司", "家里"];
  const [addTab, setAddTab] = useState<"pair" | "manual">(initialLan ? "manual" : "pair");

  // Pair tab state
  const [pairTokenInput, setPairTokenInput] = useState("");
  const [pairPeerId, setPairPeerId] = useState("");
  const [code, setCode] = useState("");
  const [pairAlias, setPairAlias] = useState("");
  const [pairGroup, setPairGroup] = useState("");
  const [pairMode, setPairMode] = useState("rdp");
  const [pairForceRelay, setPairForceRelay] = useState(false);
  const [pairBusy, setPairBusy] = useState(false);

  // Manual / Edit state
  const [name, setName] = useState(editing?.name ?? "");
  const [group, setGroup] = useState(editing?.group ?? "");
  const [pinned, setPinned] = useState(editing?.pinned ?? false);
  const [os, setOs] = useState(editing?.os ?? "windows");
  const wasQuickView = editing?.mode === "quickview";
  const wasRelayQuickView = wasQuickView && editing?.auth_mode === "trusted_key";
  const [manualMode, setMode] = useState(
    wasRelayQuickView ? "quickview" : wasQuickView ? "rdp" : editing?.mode ?? "rdp"
  );
  const [peerId, setPeerId] = useState(editing?.peer_id ?? "");
  const [password, setPassword] = useState(editing?.password ?? "");
  const [remotePort, setRemotePort] = useState(String(editing?.remote_port ?? 3389));
  const [localPort, setLocalPort] = useState(String(editing?.local_port ?? 0));
  const [direct, setDirect] = useState(editing ? isLan(editing) : initialLan);
  const lan = manualMode === "rdp" && direct;
  // LAN 的系统选择与设备 ID 模式相互独立。旧 macOS RDP 记录不自动改协议。
  const legacyMac = editing?.os === "macos" && editing.mode === "rdp";
  const [lanSystem, setLanSystem] = useState(legacyMac ? "macos-rdp" : editing?.os ?? "windows");
  const quickView = supportsQuickView && lan && lanSystem === "macos";
  const mode = quickView ? "quickview" : manualMode;
  const [address, setAddress] = useState(lan ? peerId : "");
  const [lanPort, setLanPort] = useState(lan && !wasQuickView ? remotePort : "3389");
  const [lanRdp, setLanRdp] = useState(() => initialRdp(wasQuickView ? null : editing, true, defaultRdpClient));
  const [tunnelRdp, setTunnelRdp] = useState(() => initialRdp(editing, false, defaultRdpClient));
  // QuickView 沿用 Mac 当前主屏，不携带 RDP 账号、域或分辨率。
  const rdp = quickView
    ? { ...initialRdp(null, false), preset: "", width: "", height: "" }
    : lan ? lanRdp : tunnelRdp;
  const [forceRelay, setForceRelay] = useState(editing?.force_relay ?? false);
  const [customCmd, setCustomCmd] = useState(editing?.custom_cmd ?? "");
  const [showAdvanced, setShowAdvanced] = useState(false);

  const handlePairTokenInput = (v: string) => {
    setPairTokenInput(v);
    const parsed = parsePairTokenInput(v);
    if (parsed) {
      setPairPeerId(parsed.id);
      setCode(parsed.code);
    }
  };

  const handleReadClipboard = async () => {
    let raw = "";
    try {
      raw = await api.readClipboard();
    } catch {
      raw = "";
    }
    if (!raw && navigator.clipboard?.readText) {
      try {
        raw = await navigator.clipboard.readText();
      } catch {
        raw = "";
      }
    }
    const trimmed = raw.trim();
    if (!trimmed) {
      setPairTokenInput("");
      onToast("warn", "剪贴板为空");
      return;
    }
    const parsed = parsePairTokenInput(trimmed);
    if (parsed) {
      setPairTokenInput(trimmed);
      setPairPeerId(parsed.id);
      setCode(parsed.code);
      onToast("success", "已从剪贴板识别配对口令");
    } else if (/^\d{6}$/.test(trimmed)) {
      setPairTokenInput(trimmed);
      setCode(trimmed);
      onToast("info", "已填充 6 位配对码");
    } else if (/^\d{7,12}$/.test(trimmed)) {
      setPairTokenInput(trimmed);
      setPairPeerId(trimmed);
      onToast("info", "已填充对方设备 ID");
    } else {
      setPairTokenInput("");
      onToast("warn", "剪贴板中未识别到有效配对口令");
    }
  };

  const selectModeTab = (nextMode: string) => {
    setMode(nextMode);
    if (nextMode === "rdp") {
      setOs("windows");
      setRemotePort("3389");
    } else if (nextMode === "vnc") {
      setOs("macos");
      setRemotePort("5900");
    } else if (nextMode === "rustdesk") {
      setOs("macos");
    } else if (nextMode === "ssh") {
      setOs("linux");
      setRemotePort("22");
    }
  };

  const submitPair = async () => {
    setPairBusy(true);
    try {
      const pairedName = await api.pairDevice({
        tokenOrId: pairPeerId.trim() || pairTokenInput.trim(),
        code: code.trim(),
        alias: pairAlias,
        group: pairGroup,
        mode: pairMode,
        forceRelay: pairForceRelay,
      });
      onToast("success", `配对成功！已添加免密设备「${pairedName}」`);
      onClose();
    } catch (e) {
      onToast("error", `配对失败: ${String(e)}`);
    } finally {
      setPairBusy(false);
    }
  };

  const [validate, setValidate] = useState(false);
  const validationError = () => {
    if (wasQuickView && !supportsQuickView) return "当前版本缺少 QuickView 组件";
    if (lan && !validLanAddress(address)) {
      return "请输入私网 IPv4 地址，如 192.168.1.20";
    }
    if (lan && !quickView && (!/^\d{1,5}$/.test(lanPort) || Number(lanPort) < 1 || Number(lanPort) > 65535)) {
      return "RDP 端口范围为 1 到 65535";
    }
    if (mode === "rdp" && rdp.client === "quickrdp" && rdp.preset === "multimon") {
      return multimonNotice;
    }
    if (mode === "rdp" && rdp.preset === "custom" &&
      !(+rdp.width >= 640 && +rdp.width <= 7680 && +rdp.height >= 480 && +rdp.height <= 4320)) {
      return "分辨率范围需在 640×480 到 7680×4320 之间";
    }
    return "";
  };
  const error = validationError();
  const submit = async () => {
    setValidate(true);
    if (error) return;
    try {
      await api.saveDevice({
        id: editing?.id ?? "",
        name: lan && !name.trim() ? address.trim() : name,
        os: lan ? (lanSystem === "macos-rdp" ? "macos" : lanSystem) : os,
        mode,
        peer_id: lan ? address.trim() : peerId,
        auth_mode: lan ? "lan" : editing?.auth_mode ?? "password",
        peer_pk_b64: lan ? "" : editing?.peer_pk_b64 ?? "",
        password: lan ? "" : password,
        remote_host: lan
          ? ""
          : mode === "rdp" && editing?.remote_host === "__qd_mac_v1__"
            ? "127.0.0.1"
            : editing?.remote_host ?? "127.0.0.1",
        remote_port: quickView ? 22 : lan ? Number(lanPort) : parseInt(remotePort, 10) || 3389,
        local_port: lan ? 0 : parseInt(localPort, 10) || 0,
        force_relay: lan ? false : forceRelay,
        rdp_client: rdp.client,
        rdp_username: rdp.username.trim(),
        rdp_domain: rdp.domain.trim(),
        rdp_preset: rdp.preset,
        rdp_width: Number(rdp.width) || 0,
        rdp_height: Number(rdp.height) || 0,
        rdp_fullscreen: !quickView && (rdp.preset === "custom" ? rdp.fullscreen : !rdp.preset.endsWith("_window")),
        custom_cmd: lan ? "" : customCmd,
        pinned,
        group,
        last_connected_ts: editing?.last_connected_ts ?? 0,
      });
      onToast("success", "设备已保存");
      onClose();
    } catch (e) {
      onToast("error", String(e));
    }
  };

  const isPairMode = !editing && addTab === "pair";

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card device-editor" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <span>{editing ? "编辑设备" : "添加设备"}</span>
          <button className="icon-mini-btn" onClick={onClose}>
            <X size={15} />
          </button>
        </div>
        <div className="modal-body">
          {!editing && (
            <div className="mode-tabs" style={{ gridTemplateColumns: "1fr 1fr" }}>
              <button
                type="button"
                className={`mode-tab ${addTab === "pair" ? "active" : ""}`}
                onClick={() => setAddTab("pair")}
              >
                配对码免密
              </button>
              <button
                type="button"
                className={`mode-tab ${addTab === "manual" ? "active" : ""}`}
                onClick={() => setAddTab("manual")}
              >
                手动填写
              </button>
            </div>
          )}

          {isPairMode ? (
            <>
              <div className="field">
                <label className="field-label">配对口令（快速识别）</label>
                <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
                  <input
                    className="input mono"
                    style={{ flex: 1 }}
                    value={pairTokenInput}
                    onChange={(e) => handlePairTokenInput(e.target.value)}
                    placeholder="粘贴 QD-123456789-482916，自动拆分下方 ID 与配对码"
                  />
                  {!isDevInstance && (
                    <button
                      type="button"
                      className="btn btn-icon-input"
                      title="从剪贴板粘贴并识别"
                      aria-label="从剪贴板粘贴并识别"
                      onClick={handleReadClipboard}
                    >
                      <ClipboardPaste size={15} />
                    </button>
                  )}
                </div>
              </div>

              <div className="field-row">
                <div className="field">
                  <label className="field-label">对方 9 位 ID</label>
                  <input
                    className="input mono"
                    value={pairPeerId}
                    onChange={(e) => setPairPeerId(e.target.value)}
                    placeholder="123456789"
                  />
                </div>
                <div className="field">
                  <label className="field-label">6 位配对码</label>
                  <input
                    className="input mono"
                    value={code}
                    onChange={(e) => setCode(e.target.value)}
                    placeholder="例如 482916"
                  />
                </div>
              </div>

              <div className="field-row">
                <div className="field">
                  <label className="field-label">设备备注（可选）</label>
                  <input
                    className="input"
                    value={pairAlias}
                    onChange={(e) => setPairAlias(e.target.value)}
                    placeholder="留空则使用对方电脑名"
                  />
                </div>
                <div className="field">
                  <label className="field-label">默认连接方式</label>
                  <select
                    className="select"
                    value={pairMode}
                    onChange={(e) => setPairMode(e.target.value)}
                  >
                    <option value="rdp">RDP 全屏桌面 (Windows)</option>
                    <option value="vnc">Mac 屏幕共享 (VNC)</option>
                    <option value="ssh">SSH 终端</option>
                  </select>
                </div>
              </div>

              <div className="field">
                <label className="field-label">分组标签（可选）</label>
                <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
                  <button
                    type="button"
                    className={`btn btn-sm ${pairGroup === "" ? "btn-primary" : ""}`}
                    onClick={() => setPairGroup("")}
                  >
                    无
                  </button>
                  {groupChips.map((g) => (
                    <button
                      key={g}
                      type="button"
                      className={`btn btn-sm ${pairGroup === g ? "btn-primary" : ""}`}
                      onClick={() => setPairGroup(g)}
                    >
                      {g}
                    </button>
                  ))}
                  <input
                    className="input"
                    style={{ flex: 1 }}
                    value={pairGroup}
                    onChange={(e) => setPairGroup(e.target.value)}
                    placeholder="或输入自定义分组..."
                  />
                </div>
              </div>

              <SwitchRow
                label="通过中继服务器配对（优先 P2P 失败时勾选）"
                checked={pairForceRelay}
                onChange={setPairForceRelay}
              />
            </>
          ) : (
            <>
              {!(editing && lan) && <div className="mode-tabs">
                {(
                  [
                    ["rdp", isDevInstance ? "远程桌面" : "RDP 桌面"],
                    ...(supportsQuickView && !direct ? [["quickview", "QuickView"] as const] : []),
                    ["vnc", "Mac VNC"],
                    ["rustdesk", "RustDesk"],
                    ["ssh", "SSH"],
                  ] as const
                ).map(([k, lbl]) => (
                  <button
                    key={k}
                    type="button"
                    className={`mode-tab ${manualMode === k ? "active" : ""}`}
                    onClick={() => selectModeTab(k)}
                  >
                    {lbl}
                  </button>
                ))}
              </div>}

              {manualMode === "rdp" && !editing && (
                <div className="rdp-route">
                  <span className="field-label">连接路径</span>
                  <div className="segmented">
                    <button className={`seg-btn ${!direct ? "active" : ""}`} type="button"
                      aria-pressed={!direct} onClick={() => setDirect(false)}>设备 ID</button>
                    <button className={`seg-btn ${direct ? "active" : ""}`} type="button"
                      aria-pressed={direct} onClick={() => setDirect(true)}>局域网直连</button>
                  </div>
                </div>
              )}
              {lan && <div className="rdp-tip">
                {quickView
                  ? "QuickView 共享 Mac 当前主屏。需已建立 SSH 信任，并在 Mac 上授权 QuickDesk Host 录屏和辅助功能。"
                  : lanSystem === "linux"
                    ? "请开启远程桌面并核对 RDP 端口。使用 GNOME 桌面共享时，请使用共享设置中的专用用户名和密码。"
                    : "直接连接局域网内已开启远程桌面的电脑，无需中继服务器。"}
              </div>}

              <div className="field-row">
                <div className="field">
                  <label className="field-label">设备备注名</label>
                  <input
                    className="input"
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                    placeholder="例如：公司台式机"
                  />
                </div>
                <div className="field">
                  <label className="field-label" htmlFor="device-address">{lan ? "局域网 IPv4 地址" : "设备 9 位 ID"}</label>
                  <input
                    id="device-address"
                    className="input mono"
                    value={lan ? address : peerId}
                    onChange={(e) => lan ? setAddress(e.target.value) : setPeerId(e.target.value)}
                    placeholder={lan ? "192.168.1.20" : "123456789"}
                  />
                </div>
              </div>

              {lan ? (
                <div className="field-row">
                  <label className="field">
                    <span className="field-label">系统类型</span>
                    <select className="select" value={lanSystem} onChange={e => setLanSystem(e.target.value)}>
                      <option value="windows">Windows</option>
                      {supportsQuickView && <option value="macos">macOS（QuickView）</option>}
                      {legacyMac && <option value="macos-rdp">macOS（RDP）</option>}
                      <option value="linux">Linux</option>
                    </select>
                  </label>
                  <label className="field">
                    <span className="field-label">{quickView ? "SSH 端口（固定）" : "RDP 端口"}</span>
                    <input className="input mono" value={quickView ? "22" : lanPort} readOnly={quickView} inputMode="numeric"
                      onChange={e => setLanPort(e.target.value)} />
                  </label>
                </div>
              ) : editing?.auth_mode === "trusted_key" ? (
                <div className="field">
                  <label className="field-label">认证方式</label>
                  <div>
                    <span className="pill pill-green">
                      <span className="pill-dot" />
                      已配对免密公钥信任
                    </span>
                  </div>
                </div>
              ) : (
                <div className="field">
                  <label className="field-label">隧道密码</label>
                  <input
                    className="input"
                    type="password"
                    value={password}
                    onChange={(e) => setPassword(e.target.value)}
                    placeholder="对方 RustDesk 固定密码（原版模式可留空）"
                  />
                </div>
              )}

              {/* Spacious Group Tag Chips */}
              <div className="field">
                <label className="field-label">分组标签（可选）</label>
                <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
                  <button
                    type="button"
                    className={`btn btn-sm ${group === "" ? "btn-primary" : ""}`}
                    onClick={() => setGroup("")}
                  >
                    无
                  </button>
                  {groupChips.map((g) => (
                    <button
                      key={g}
                      type="button"
                      className={`btn btn-sm ${group === g ? "btn-primary" : ""}`}
                      onClick={() => setGroup(g)}
                    >
                      {g}
                    </button>
                  ))}
                  <input
                    className="input"
                    style={{ flex: 1 }}
                    value={group}
                    onChange={(e) => setGroup(e.target.value)}
                    placeholder="或输入自定义分组..."
                  />
                </div>
              </div>

              {mode === "rdp" && (
                <RdpFields value={rdp} onChange={lan ? setLanRdp : setTunnelRdp} />
              )}

              <SwitchRow
                label="置顶显示在设备列表最前"
                checked={pinned}
                onChange={setPinned}
              />

              {!lan && <div>
                <button
                  type="button"
                  className="advanced-toggle"
                  onClick={() => setShowAdvanced(!showAdvanced)}
                >
                  {showAdvanced ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
                  <span>高级选项（端口 / 系统 / 中继）</span>
                </button>

                {showAdvanced && (
                  <div className="advanced-box" style={{ marginTop: 6 }}>
                    <div className="field-row">
                      <div className="field">
                        <label className="field-label">系统类型</label>
                        <select className="select" value={os} onChange={(e) => setOs(e.target.value)}>
                          <option value="windows">Windows</option>
                          <option value="macos">macOS</option>
                          <option value="linux">Linux</option>
                        </select>
                      </div>
                      <div className="field">
                        <label className="field-label">连接模式</label>
                        <select className="select" value={mode} onChange={(e) => setMode(e.target.value)}>
                          <option value="rdp">RDP 桌面</option>
                          <option value="vnc">VNC 屏幕共享</option>
                          <option value="rustdesk">原版 RustDesk</option>
                          <option value="ssh">SSH 终端</option>
                          <option value="tcp">通用 TCP 转发</option>
                        </select>
                      </div>
                    </div>

                    {mode !== "rustdesk" && (
                      <div className="field-row">
                        <div className="field">
                          <label className="field-label">远端端口</label>
                          <input
                            className="input mono"
                            value={remotePort}
                            onChange={(e) => setRemotePort(e.target.value)}
                          />
                        </div>
                        <div className="field">
                          <label className="field-label">本地端口（0 为自动）</label>
                          <input
                            className="input mono"
                            value={localPort}
                            onChange={(e) => setLocalPort(e.target.value)}
                          />
                        </div>
                      </div>
                    )}

                    {(mode === "vnc" || mode === "tcp") && (
                      <div className="field">
                        <label className="field-label">启动命令（可选）</label>
                        <input
                          className="input"
                          value={customCmd}
                          onChange={(e) => setCustomCmd(e.target.value)}
                          placeholder="例如：vncviewer.exe 127.0.0.1:{port}"
                        />
                      </div>
                    )}

                    <SwitchRow
                      label="强制走中继服务器（一般无需开启）"
                      checked={forceRelay}
                      onChange={setForceRelay}
                    />
                  </div>
                )}
              </div>}
            </>
          )}
        </div>
        <div className="modal-foot">
          {validate && !isPairMode && error && (
            <span className="rdp-error" role="alert">{error}</span>
          )}
          <button className="btn" onClick={onClose}>
            取消
          </button>
          {isPairMode ? (
            <button className="btn btn-primary" disabled={pairBusy} onClick={submitPair}>
              {pairBusy ? "正在配对..." : "立即配对"}
            </button>
          ) : (
            <button className="btn btn-primary" onClick={submit}>
              保存设备
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
