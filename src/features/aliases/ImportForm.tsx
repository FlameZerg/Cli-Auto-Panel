import { useState } from "react";
import { joinPath } from "./configNames";
import type { Bootstrap, Change, Kind } from "../../types";
import { useI18n } from "../../theme";

export function ImportForm({ kind, data, disabled, onSubmit, onDirty, onTransfer }: {
  kind: Kind; data: Bootstrap; disabled: boolean; onSubmit: (change: Change) => void; onDirty: () => void;
  onTransfer: (action: "export" | "import", onResult: (path: string | null) => void) => void;
}) {
  const { t } = useI18n();
  const [path, setPath] = useState("");
  const [result, setResult] = useState<string | null>();
  function transfer(action: "export" | "import") {
    setResult(undefined);
    onTransfer(action, setResult);
  }
  // 与新建入口及后端受管范围保持一致，不再展示固定 E 盘路径。
  const root = (kind === "codex" ? data.codexRoot : data.claudeRoot).replace(/[\\/]+$/, "");
  const pattern = kind === "codex" ? "config.*.toml" : "settings.*.json";
  return <div className="form-section">
    {/* 整包覆盖两个产品，只有下方单文件入口随产品页签切换。 */}
    <h2>{t("导入与导出")}</h2>
    <p>{t("Windows 与 macOS 可互相导入。迁移包包含 Codex 和 Claude 已保存的受管配置、命令名、通用配置、绑定、优先级、分组、排序与偏好。")}</p>
    <p className="muted" id="transfer-hint">{t("迁移包以明文保存，配置中可能含有密钥。请妥善保管，只导入可信文件。")}</p>
    <div className="actions">
      <button type="button" className="primary" disabled={disabled} aria-describedby="transfer-hint"
        onClick={() => transfer("export")}>{t("导出全部数据")}</button>
      <button type="button" disabled={disabled} aria-describedby="transfer-hint" aria-haspopup="dialog"
        onClick={() => transfer("import")}>{t("导入全部数据")}</button>
    </div>
    {result !== undefined && <p className="file-path" role="status">
      {result === null ? t("迁移包与本机数据一致。") : t("迁移文件保存至 {path}", { path: result })}
    </p>}
    <h2 className="file-actions">{t("手动导入已有配置")}</h2>
    {/* 输入范围作为表单说明展示，不记录为警告或错误消息。 */}
    <p className="file-path">{t("仅接受 {path}{exclusion}。", { path: joinPath(root, pattern),
      exclusion: kind === "claude" ? t("，不包括 settings.local.json") : "" })}</p>
    <label>{t("文件绝对路径")}<input value={path} disabled={disabled} onChange={(e) => { setPath(e.target.value); onDirty(); }} /></label>
    <button className="primary" disabled={disabled || !path.trim()}
      onClick={() => onSubmit({ type: "importConfig", kind, path: path.trim() })}>{t("导入配置")}</button>
  </div>;
}
