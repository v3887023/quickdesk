import { X } from "lucide-react";
import { api } from "../../api";
import type { DeviceConfig } from "../../types";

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
            删除设备会断开当前连接。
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
