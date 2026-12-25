import { useEffect, useRef, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  ClipboardPaste,
  Download,
  Edit3,
  ExternalLink,
  Plus,
  Trash2,
  X,
} from "lucide-react";
import { api, formatReleaseNotes } from "../api";
import type { DeviceConfig, UpdateInfo, UpdateProgress } from "../types";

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
  existingGroups,
  onClose,
  onToast,
}: {
  editing: DeviceConfig | null;
  existingGroups: string[];
  onClose: () => void;
  onToast: (kind: "info" | "success" | "warn" | "error", msg: string) => void;
}) {
  const groupChips = existingGroups.length > 0 ? existingGroups : ["公司", "家里"];
  const [addTab, setAddTab] = useState<"pair" | "manual">("pair");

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
  const [mode, setMode] = useState(editing?.mode ?? "rdp");
  const [peerId, setPeerId] = useState(editing?.peer_id ?? "");
  const [password, setPassword] = useState(editing?.password ?? "");
  const [remotePort, setRemotePort] = useState(String(editing?.remote_port ?? 3389));
  const [localPort, setLocalPort] = useState(String(editing?.local_port ?? 0));
  const [rdpPreset, setRdpPreset] = useState(
    editing?.rdp_preset === "2k_window"
      ? "2k_fullscreen"
      : editing?.rdp_preset === "1080p_window"
        ? "1080p_fullscreen"
        : (editing?.rdp_preset ?? "2k_fullscreen")
  );
  const [rdpWidth, setRdpWidth] = useState(
    String(editing?.rdp_width && editing.rdp_width >= 640 ? editing.rdp_width : 3840)
  );
  const [rdpHeight, setRdpHeight] = useState(
    String(editing?.rdp_height && editing.rdp_height >= 480 ? editing.rdp_height : 2160)
  );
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

  const submit = async () => {
    try {
      await api.saveDevice({
        id: editing?.id ?? "",
        name,
        os,
        mode,
        peer_id: peerId,
        auth_mode: editing?.auth_mode ?? "password",
        peer_pk_b64: editing?.peer_pk_b64 ?? "",
        password,
        remote_host: editing?.remote_host ?? "127.0.0.1",
        remote_port: parseInt(remotePort, 10) || 3389,
        local_port: parseInt(localPort, 10) || 0,
        force_relay: forceRelay,
        rdp_preset: rdpPreset,
        rdp_width: parseInt(rdpWidth, 10) || 0,
        rdp_height: parseInt(rdpHeight, 10) || 0,
        rdp_fullscreen: true,
        custom_cmd: customCmd,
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
      <div className="modal-card" onClick={(e) => e.stopPropagation()}>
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
                  <button
                    type="button"
                    className="btn btn-icon-input"
                    title="从剪贴板粘贴并识别"
                    aria-label="从剪贴板粘贴并识别"
                    onClick={handleReadClipboard}
                  >
                    <ClipboardPaste size={15} />
                  </button>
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
              {/* Full-width 4-option Mode Tabs */}
              <div className="mode-tabs">
                {(
                  [
                    ["rdp", "Windows RDP"],
                    ["vnc", "Mac VNC"],
                    ["rustdesk", "RustDesk"],
                    ["ssh", "SSH"],
                  ] as const
                ).map(([k, lbl]) => (
                  <button
                    key={k}
                    type="button"
                    className={`mode-tab ${mode === k ? "active" : ""}`}
                    onClick={() => selectModeTab(k)}
                  >
                    {lbl}
                  </button>
                ))}
              </div>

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
                  <label className="field-label">设备 9 位 ID</label>
                  <input
                    className="input mono"
                    value={peerId}
                    onChange={(e) => setPeerId(e.target.value)}
                    placeholder="123456789"
                  />
                </div>
              </div>

              {editing?.auth_mode === "trusted_key" ? (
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
                <div className="field">
                  <label className="field-label">RDP 画面分辨率（默认全屏）</label>
                  <select
                    className="select"
                    value={rdpPreset}
                    onChange={(e) => setRdpPreset(e.target.value)}
                  >
                    <option value="fullscreen_auto">自适应（匹配当前显示器）</option>
                    <option value="multimon">多屏全屏（双屏 / 多显示器）</option>
                    <option value="4k_fullscreen">4K (3840×2160)</option>
                    <option value="2k_fullscreen">2K (2560×1440)</option>
                    <option value="1080p_fullscreen">1080P (1920×1080)</option>
                    <option value="custom">自定义宽高分辨率...</option>
                  </select>
                  {rdpPreset === "custom" && (
                    <div className="res-custom-row" style={{ marginTop: 6 }}>
                      <input
                        className="input mono"
                        value={rdpWidth}
                        onChange={(e) => setRdpWidth(e.target.value.replace(/\D/g, ""))}
                        placeholder="宽 (如 3440)"
                      />
                      <span style={{ color: "var(--text-muted)" }}>×</span>
                      <input
                        className="input mono"
                        value={rdpHeight}
                        onChange={(e) => setRdpHeight(e.target.value.replace(/\D/g, ""))}
                        placeholder="高 (如 1440)"
                      />
                    </div>
                  )}
                </div>
              )}

              <SwitchRow
                label="置顶显示在设备列表最前"
                checked={pinned}
                onChange={setPinned}
              />

              {/* Collapsible Advanced Options */}
              <div>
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
                          <option value="rdp">RDP 全屏桌面</option>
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
              </div>
            </>
          )}
        </div>
        <div className="modal-foot">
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

export function DeleteConfirmModal({
  device,
  onClose,
  onToast,
}: {
  device: DeviceConfig;
  onClose: () => void;
  onToast: (kind: "info" | "success" | "warn" | "error", msg: string) => void;
}) {
  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" style={{ width: 380 }} onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <span>确认删除设备</span>
          <button className="icon-mini-btn" onClick={onClose}>
            <X size={15} />
          </button>
        </div>
        <div className="modal-body">
          <div style={{ fontSize: 13.5 }}>
            确定要删除设备 <strong>「{device.name}」</strong> 吗？
          </div>
          <div style={{ fontSize: 12, color: "var(--text-muted)" }}>
            若当前正在连接，将同步断开该隧道。
          </div>
        </div>
        <div className="modal-foot">
          <button className="btn" onClick={onClose}>
            取消
          </button>
          <button
            className="btn btn-danger-soft"
            onClick={async () => {
              await api.deleteDevice(device.id);
              onToast("info", `已删除「${device.name}」`);
              onClose();
            }}
          >
            确认删除
          </button>
        </div>
      </div>
    </div>
  );
}

export function ManageGroupsModal({
  groups,
  onClose,
  onRenamed,
  onDeleted,
  onToast,
}: {
  groups: Array<[string, number]>;
  onClose: () => void;
  onRenamed: (oldName: string, newName: string) => void;
  onDeleted: (name: string) => void;
  onToast: (kind: "info" | "success" | "warn" | "error", msg: string) => void;
}) {
  const [editingName, setEditingName] = useState<string | null>(null);
  const [draftName, setDraftName] = useState("");
  const [confirmDelName, setConfirmDelName] = useState<string | null>(null);
  const [newName, setNewName] = useState("");

  const handleRename = async (oldName: string) => {
    const trimmed = draftName.trim();
    if (!trimmed) {
      onToast("warn", "分组名称不能为空");
      return;
    }
    try {
      await api.renameGroup(oldName, trimmed);
      setEditingName(null);
      onRenamed(oldName, trimmed);
      if (oldName !== trimmed) {
        onToast("success", `已重命名为「${trimmed}」`);
      }
    } catch (e) {
      onToast("error", String(e));
    }
  };

  const handleAdd = async () => {
    const trimmed = newName.trim();
    if (!trimmed) return;
    try {
      await api.addGroup(trimmed);
      setNewName("");
      onToast("success", `已新建分组「${trimmed}」`);
    } catch (e) {
      onToast("error", String(e));
    }
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" style={{ width: 440 }} onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <span>管理分组</span>
          <button className="icon-mini-btn" onClick={onClose}>
            <X size={15} />
          </button>
        </div>
        <div className="modal-body" style={{ gap: 8 }}>
          {groups.length === 0 ? (
            <div style={{ padding: "14px 0", textAlign: "center", color: "var(--text-muted)" }}>
              暂无自定义分组
            </div>
          ) : (
            <div style={{ display: "flex", flexDirection: "column" }}>
              {groups.map(([gname, cnt]) => (
                <div key={gname} className="setting-row">
                  {editingName === gname ? (
                    <div style={{ display: "flex", alignItems: "center", gap: 6, width: "100%" }}>
                      <input
                        autoFocus
                        className="input"
                        style={{ height: 30, flex: 1 }}
                        value={draftName}
                        onChange={(e) => setDraftName(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") handleRename(gname);
                          if (e.key === "Escape") setEditingName(null);
                        }}
                      />
                      <button
                        type="button"
                        className="btn btn-sm btn-primary"
                        onClick={() => handleRename(gname)}
                      >
                        保存
                      </button>
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={() => setEditingName(null)}
                      >
                        取消
                      </button>
                    </div>
                  ) : confirmDelName === gname ? (
                    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", width: "100%", gap: 8 }}>
                      <span style={{ fontSize: 12, color: "var(--pill-rose-fg)" }}>
                        确认删除「{gname}」？设备将移至未分组
                      </span>
                      <div style={{ display: "flex", gap: 6, flexShrink: 0 }}>
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={() => setConfirmDelName(null)}
                        >
                          取消
                        </button>
                        <button
                          type="button"
                          className="btn btn-sm btn-danger-soft"
                          onClick={async () => {
                            await api.deleteGroup(gname);
                            setConfirmDelName(null);
                            onDeleted(gname);
                            onToast("info", `已删除分组「${gname}」`);
                          }}
                        >
                          确认删除
                        </button>
                      </div>
                    </div>
                  ) : (
                    <>
                      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                        <span style={{ fontWeight: 600 }}>{gname}</span>
                        <span className="pill pill-gray tabular" style={{ padding: "1px 7px", fontSize: 11 }}>
                          {cnt} 台设备
                        </span>
                      </div>
                      <div style={{ display: "flex", gap: 4 }}>
                        <button
                          type="button"
                          className="btn btn-sm"
                          title="重命名"
                          onClick={() => {
                            setConfirmDelName(null);
                            setEditingName(gname);
                            setDraftName(gname);
                          }}
                        >
                          <Edit3 size={12} />
                          重命名
                        </button>
                        <button
                          type="button"
                          className="btn btn-sm btn-danger-soft"
                          title="删除分组"
                          onClick={() => {
                            setEditingName(null);
                            setConfirmDelName(gname);
                          }}
                        >
                          <Trash2 size={12} />
                          删除
                        </button>
                      </div>
                    </>
                  )}
                </div>
              ))}
            </div>
          )}

          <div className="dropdown-sep" style={{ margin: "4px 0" }} />
          <div style={{ display: "flex", gap: 6 }}>
            <input
              className="input"
              style={{ height: 32 }}
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              placeholder="输入新分组名称..."
              onKeyDown={(e) => {
                if (e.key === "Enter") handleAdd();
              }}
            />
            <button type="button" className="btn btn-sm" onClick={handleAdd}>
              <Plus size={13} />
              新增
            </button>
          </div>
        </div>
        <div className="modal-foot">
          <button className="btn" onClick={onClose}>
            完成
          </button>
        </div>
      </div>
    </div>
  );
}

function formatBytesMb(bytes: number): string {
  if (!bytes || bytes <= 0) return "0 MB";
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function formatSpeed(bps?: number): string {
  if (!bps || bps <= 0) return "";
  if (bps >= 1024 * 1024) return ` · ${(bps / (1024 * 1024)).toFixed(1)} MB/s`;
  return ` · ${Math.round(bps / 1024)} KB/s`;
}

export function UpdateModal({
  info,
  autoStart = false,
  onClose,
  onToast,
}: {
  info: UpdateInfo;
  autoStart?: boolean;
  onClose: () => void;
  onToast: (kind: "info" | "success" | "warn" | "error", msg: string) => void;
}) {
  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<UpdateProgress | null>(null);
  const autoStartedRef = useRef(false);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    api.onUpdateProgress((p) => {
      setProgress(p);
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      unlisten?.();
    };
  }, []);

  const handleInstall = async () => {
    setInstalling(true);
    try {
      await api.installUpdate();
    } catch (e) {
      setInstalling(false);
      onToast("error", String(e));
    }
  };

  useEffect(() => {
    if (autoStart && info.download_url && !autoStartedRef.current) {
      autoStartedRef.current = true;
      void handleInstall();
    }
  }, [autoStart, info.download_url]);

  return (
    <div className="modal-backdrop" onClick={() => !installing && onClose()}>
      <div className="modal-card" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <span>发现新版本</span>
          <button
            className="icon-mini-btn"
            disabled={installing}
            onClick={onClose}
          >
            <X size={15} />
          </button>
        </div>
        <div className="modal-body">
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <span className="pill pill-gray mono">当前 v{info.current_version}</span>
            <span style={{ color: "var(--text-muted)", fontSize: 12 }}>→</span>
            <span className="pill pill-green mono">
              <span className="pill-dot" />
              最新 v{info.latest_version}
            </span>
            {info.asset_size > 0 && (
              <span style={{ fontSize: 12, color: "var(--text-muted)", marginLeft: "auto" }}>
                {formatBytesMb(info.asset_size)}
              </span>
            )}
          </div>

          <div className="release-notes-box">
            {formatReleaseNotes(info.release_notes, `${info.release_name} 已发布。`)}
          </div>

          {installing && progress && (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <div
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  fontSize: 12,
                  color: "var(--text-secondary)",
                }}
              >
                <span>{progress.stage}</span>
                <span className="mono">
                  {progress.percent}%
                  {progress.total > 0
                    ? ` (${formatBytesMb(progress.downloaded)} / ${formatBytesMb(progress.total)})`
                    : ""}
                  {formatSpeed(progress.speed_bps)}
                </span>
              </div>
              <div className="progress-track">
                <div className="progress-fill" style={{ width: `${progress.percent}%` }} />
              </div>
            </div>
          )}
        </div>
        <div className="modal-foot">
          <button
            type="button"
            className="btn"
            disabled={installing}
            onClick={() => api.openUrl(info.html_url)}
          >
            <ExternalLink size={13} />
            打开 Release 页面
          </button>
          <button
            type="button"
            className="btn"
            disabled={installing}
            onClick={onClose}
          >
            稍后
          </button>
          {info.download_url && (
            <button
              type="button"
              className="btn btn-primary"
              disabled={installing}
              onClick={handleInstall}
            >
              <Download size={13} />
              {installing ? "正在更新..." : "立即下载并更新"}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
