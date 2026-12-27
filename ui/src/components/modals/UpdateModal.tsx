import { useEffect, useRef, useState } from "react";
import { Download, ExternalLink, X } from "lucide-react";
import { api, formatReleaseNotes } from "../../api";
import type { UpdateInfo, UpdateProgress } from "../../types";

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
