import { useState } from "react";
import { Copy, KeyRound, Play, Radio, ShieldCheck, Square, Trash2, Users } from "lucide-react";
import { api } from "../api";
import type { AppSnapshot } from "../types";

interface HostViewProps {
  snap: AppSnapshot;
  onToast: (kind: "info" | "success" | "warn" | "error", msg: string) => void;
}

export function HostView({ snap, onToast }: HostViewProps) {
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const host = snap.config.host;
  const controllerNames = Array.from(
    new Set((snap.active_host_sessions ?? []).map((s) => s.client_name).filter(Boolean))
  );
  const hasServer =
    Boolean(snap.config.server.id_server.trim()) && Boolean(snap.config.server.key.trim());
  const isServiceDegraded = Boolean(
    snap.host_service_installed && snap.host_service_running === false
  );

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      {/* Card 1: Host Service & Pairing */}
      <div className="card">
        <div className="card-header">
          <div className="card-title-row">
            <Radio size={15} style={{ color: "var(--text-muted)" }} />
            <span>本机被控</span>
            {controllerNames.length > 0 ? (
              <span className="pill pill-indigo">
                <span className="pill-dot" />
                正在被「{controllerNames.join("、")}」控制
              </span>
            ) : snap.host_online && isServiceDegraded ? (
              <span
                className="pill"
                style={{ background: "rgba(245, 158, 11, 0.16)", color: "#f59e0b" }}
              >
                <span className="pill-dot" style={{ background: "#f59e0b" }} />
                降级在线（无锁屏权限）
              </span>
            ) : snap.host_online ? (
              <span className="pill pill-green">
                <span className="pill-dot" />
                在线
              </span>
            ) : (
              <span className="pill pill-gray">未上线</span>
            )}
          </div>

          {snap.host_running ? (
            <button className="btn btn-sm btn-danger-soft" onClick={() => api.stopHost()}>
              <Square size={12} />
              停止服务
            </button>
          ) : (
            <button
              className="btn btn-sm btn-primary"
              disabled={!hasServer}
              onClick={async () => {
                try {
                  await api.startHost();
                } catch (e) {
                  onToast("error", String(e));
                }
              }}
            >
              <Play size={12} />
              启动服务
            </button>
          )}
        </div>

        <div className="card-body">
          {isServiceDegraded && (
            <div
              className="setting-row"
              style={{
                background: "rgba(245, 158, 11, 0.1)",
                border: "1px solid rgba(245, 158, 11, 0.28)",
                borderRadius: 8,
                padding: "8px 12px",
                marginBottom: 4,
              }}
            >
              <span style={{ fontSize: 12.5, color: "#f59e0b" }}>
                SYSTEM 后台服务未运行，当前处于普通权限降级模式（锁屏无法解锁/无法恢复虚拟屏）
              </span>
              <button
                className="btn btn-sm"
                disabled={busyKey !== null}
                onClick={async () => {
                  setBusyKey("recover-system");
                  try {
                    const msg = await api.installHostAutostart(true);
                    onToast("success", msg);
                  } catch (e) {
                    onToast("error", String(e));
                  } finally {
                    setBusyKey(null);
                  }
                }}
              >
                一键恢复 SYSTEM 服务
              </button>
            </div>
          )}
          <div className="setting-row">
            <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
              <span style={{ color: "var(--text-secondary)", width: 84 }}>本机识别码</span>
              <span className="mono" style={{ fontSize: 16, fontWeight: 600 }}>
                {host.host_id}
              </span>
              <button
                className="btn btn-sm"
                onClick={() => {
                  navigator.clipboard.writeText(host.host_id);
                  onToast("success", "已复制本机设备 ID");
                }}
              >
                <Copy size={12} />
                复制
              </button>
            </div>
            <span className="mono" style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
              端口 {host.allowed_ports.join(", ")}
            </span>
          </div>

          <div className="setting-row">
            <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
              <span style={{ color: "var(--text-secondary)", width: 84 }}>6 位配对码</span>
              {snap.active_pair_code ? (
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <span className="pill pill-green mono" style={{ fontSize: 13 }}>
                    {snap.active_pair_code.code} · {snap.active_pair_code.remaining_secs}s
                  </span>
                  <button
                    className="btn btn-sm"
                    onClick={() => {
                      navigator.clipboard.writeText(snap.active_pair_code!.token);
                      onToast("success", "已复制完整配对口令");
                    }}
                  >
                    <Copy size={12} />
                    复制口令
                  </button>
                </div>
              ) : (
                <span style={{ fontSize: 12, color: "var(--text-muted)" }}>未生成</span>
              )}
            </div>

            <button
              className="btn btn-sm"
              onClick={async () => {
                const info = await api.generatePairCode();
                await navigator.clipboard.writeText(info.token);
                onToast("success", "已生成 6 位配对码并复制口令");
              }}
            >
              <KeyRound size={12} />
              {snap.active_pair_code ? "重新生成" : "生成配对码"}
            </button>
          </div>
        </div>
      </div>

      {/* Card 2: Windows One-Click Setup */}
      <div className="card">
        <div className="card-header">
          <div className="card-title-row">
            <ShieldCheck size={15} style={{ color: "var(--text-muted)" }} />
            <span>Windows 快捷配置</span>
          </div>
        </div>
        <div className="card-body">
          {[
            {
              key: "autostart",
              label:
                snap.host_service_installed && snap.host_service_running === false
                  ? "后台服务自启 (SYSTEM · 已安装但未运行，重开即可恢复)"
                  : "后台服务自启 (SYSTEM · 支持锁屏/UAC)",
              title: "以 SYSTEM 权限后台运行被控服务：支持 Windows 锁屏界面、UAC 提权弹窗与开机免登录远控",
              checked: snap.host_service_installed,
              onToggle: () => api.installHostAutostart(!snap.host_service_installed),
            },
            {
              key: "qv-privacy",
              label: "QuickView 隐私屏（远控时实体屏黑屏）",
              title: "远控期间把公司显示器遮蔽为纯黑，远程画面完全不受影响；断开连接后自动恢复",
              checked: Boolean(host.quickview_privacy_screen),
              onToggle: () =>
                api.setHostPrivacyOptions({ privacyScreen: !host.quickview_privacy_screen }),
            },
            {
              key: "qv-vdd",
              label: snap.virtual_display_driver_installed
                ? "QuickView 虚拟显示器（真熄屏·任意分辨率）"
                : "QuickView 虚拟显示器（点击安装微软签名驱动）",
              title:
                "使用微软签名的 Parsec 虚拟显示器：配合隐私屏可让物理显示器彻底无信号黑屏（不显示光标与 UAC），并支持无显示器或任意分辨率/比例",
              checked: snap.virtual_display_driver_installed && Boolean(host.quickview_virtual_display),
              onToggle: () =>
                snap.virtual_display_driver_installed
                  ? api.setHostPrivacyOptions({
                      virtualDisplay: !host.quickview_virtual_display,
                    })
                  : api.installVirtualDisplayDriver(),
            },
            {
              key: "qv-autolock",
              label: "QuickView 断开后自动锁屏",
              title: "QuickView 远程会话全部断开后自动锁定本机 Windows（配合 SYSTEM 服务可在锁屏状态下再次连入解锁）",
              checked: Boolean(host.quickview_lock_on_disconnect),
              onToggle: () =>
                api.setHostPrivacyOptions({
                  lockOnDisconnect: !host.quickview_lock_on_disconnect,
                }),
            },
            {
              key: "gpu",
              label: "RDP 硬件加速 (GPU)",
              title: "开启 Windows 远程桌面与 GPU 硬件编码（H.264 / AVC444），提升清晰度并降低 CPU 占用",
              checked: snap.rdp_gpu_enabled,
              onToggle: () => api.setRdpGpu(!snap.rdp_gpu_enabled),
            },
            {
              key: "60fps",
              label: "解锁 RDP 60 FPS",
              title: "解除 Windows RDP 默认 30 FPS 帧率上限（重新连接或注销会话后生效）",
              checked: snap.rdp_60fps_enabled,
              onToggle: () => api.setRdp60Fps(!snap.rdp_60fps_enabled),
            },
            {
              key: "guard",
              label: "断开自动切回实体屏并锁屏",
              title: "RDP 断开时自动把会话切回本机实体显示器并锁屏，避免回公司唤醒显示器时黑屏",
              checked: snap.rdp_disconnect_guard_enabled,
              onToggle: () => api.setRdpDisconnectGuard(!snap.rdp_disconnect_guard_enabled),
            },
          ].map((item) => (
            <div key={item.key} className="setting-row" title={item.title}>
              <span>{item.label}</span>
              <button
                type="button"
                role="switch"
                aria-checked={item.checked}
                disabled={busyKey !== null}
                className={`switch ${item.checked ? "on" : ""}`}
                onClick={async () => {
                  setBusyKey(item.key);
                  try {
                    const msg = await item.onToggle();
                    onToast("success", msg);
                  } catch (e) {
                    onToast("error", String(e));
                  } finally {
                    setBusyKey(null);
                  }
                }}
              >
                <span className="switch-thumb" />
              </button>
            </div>
          ))}
        </div>
      </div>

      {/* Card 3: Trusted Clients */}
      <div className="card">
        <div className="card-header">
          <div className="card-title-row">
            <Users size={15} style={{ color: "var(--text-muted)" }} />
            <span>已信任设备</span>
            <span className="pill pill-gray tabular">{host.trusted_clients.length}</span>
          </div>
        </div>
        <div className="card-body">
          {host.trusted_clients.length === 0 ? (
            <div style={{ color: "var(--text-muted)", fontSize: 12.5 }}>暂无已信任设备</div>
          ) : (
            host.trusted_clients.map((tc) => (
              <div key={tc.public_key} className="setting-row">
                <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                  <span style={{ fontWeight: 600 }}>{tc.name}</span>
                  <span className="mono" style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                    {tc.public_key.slice(0, 14)}...
                  </span>
                </div>
                <button
                  className="btn btn-sm btn-danger-soft"
                  onClick={async () => {
                    await api.removeTrustedClient(tc.public_key);
                    onToast("info", `已移除「${tc.name}」的信任授权`);
                  }}
                >
                  <Trash2 size={12} />
                  移除
                </button>
              </div>
            ))
          )}

          {snap.host_logs.length > 0 && (
            <div
              style={{
                marginTop: 10,
                paddingTop: 10,
                borderTop: "1px solid var(--border-hairline)",
                display: "flex",
                flexDirection: "column",
                gap: 3,
              }}
            >
              {snap.host_logs
                .slice(-4)
                .reverse()
                .map((line, i) => (
                  <div key={i} className="mono" style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                    {line}
                  </div>
                ))}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
