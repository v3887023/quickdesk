import { useEffect, useState } from "react";
import { ArrowDownToLine, ArrowUpFromLine, CircleX } from "lucide-react";
import type { Props, Transfer } from "./bridge";
import "./transfers.css";

const statusText = { finished: "已传完", failed: "失败", stopped: "已停止", cancelled: "已取消" };

function size(bytes: number) {
  const units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
  let i = 0;
  while (bytes >= 1024 && i < units.length - 1) {
    bytes /= 1024;
    i++;
  }
  return (i && bytes < 100 ? +bytes.toFixed(1) : Math.floor(bytes)) + " " + units[i];
}

function Batch({ transfer: t, cancel }: { transfer: Transfer; cancel: () => void }) {
  const [clicked, setClicked] = useState(false);
  const pending = clicked || t.cancelling;
  useEffect(() => {
    if (!clicked) return;
    // 等主进程向同一会话的各窗口同步取消状态时，防止重复提交。
    const timer = window.setTimeout(() => setClicked(false), 800);
    return () => window.clearTimeout(timer);
  }, [clicked]);

  const upload = t.direction === "up";
  const Icon = upload ? ArrowUpFromLine : ArrowDownToLine;
  const direction = upload ? "上传" : "下载";
  const percent = t.total ? Math.min(100, Math.floor(t.done / t.total * 100)) : undefined;
  const amount = size(t.done) + (t.total == null ? "" : " / " + size(t.total));
  const running = t.status === "running";
  const unknown = running && percent == null && !pending;
  const label = t.status !== "running" ? statusText[t.status] :
    pending ? "取消中" : percent == null ? "传输中" : percent + "%";
  const summary = direction + " · " + t.files + " 个文件 · " + amount + " · " + label;
  return <div className="lab-transfer tabular" data-status={t.status} title={summary}>
    <Icon size={14} aria-label={direction} />
    <div className="lab-transfer-info" data-unknown={unknown}>
      <span className="lab-transfer-amount">{amount}</span>
      <strong>{label}</strong>
      {running && <progress aria-label={direction} aria-valuetext={summary} max={100} value={percent} />}
    </div>
    {running && <button type="button" disabled={pending} title={"取消" + direction} aria-label={"取消" + direction}
      onMouseDown={e => e.preventDefault()} onClick={() => { setClicked(true); cancel(); }}>
      <CircleX size={15} />
    </button>}
  </div>;
}

export function TransferStrip({ state, send }: Props) {
  if (!state.transfers?.length) return null;
  return <div className="lab-transfers" role="group" aria-label="文件传输">
    {state.transfers.map(t => <Batch key={state.active + ":" + t.id} transfer={t}
      cancel={() => send("cancelTransfer", { index: state.active, id: t.id })} />)}
  </div>;
}
