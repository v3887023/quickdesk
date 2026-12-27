import { useState } from "react";
import { Edit3, Plus, Trash2, X } from "lucide-react";
import { api } from "../../api";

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
