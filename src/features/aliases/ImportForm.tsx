import { useState } from "react";
import { joinPath } from "./configNames";
import type { Bootstrap, Change, Kind } from "../../types";
import { useI18n } from "../../theme";

export function ImportForm({ kind, data, disabled, onSubmit, onDirty }: {
  kind: Kind; data: Bootstrap; disabled: boolean; onSubmit: (change: Change) => void; onDirty: () => void;
}) {
  const { t } = useI18n();
  const [path, setPath] = useState("");
  // 与新建入口及后端受管范围保持一致，不再展示固定 E 盘路径。
  const root = (kind === "codex" ? data.codexRoot : data.claudeRoot).replace(/[\\/]+$/, "");
  const pattern = kind === "codex" ? "config.*.toml" : "settings.*.json";
  return <div className="form-section">
    <h2>{t("手动导入已有配置")}</h2>
    {/* 输入范围作为表单说明展示，不记录为警告或错误消息。 */}
    <p className="file-path">{t("仅接受 {path}{exclusion}。", { path: joinPath(root, pattern),
      exclusion: kind === "claude" ? t("，不包括 settings.local.json") : "" })}</p>
    <label>{t("文件绝对路径")}<input value={path} disabled={disabled} onChange={(e) => { setPath(e.target.value); onDirty(); }} /></label>
    <button className="primary" disabled={disabled || !path.trim()}
      onClick={() => onSubmit({ type: "importConfig", kind, path: path.trim() })}>{t("导入配置")}</button>
  </div>;
}
