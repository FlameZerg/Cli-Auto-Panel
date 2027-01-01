import { CodeEditor } from "../../components/CodeEditor";
import { EditorActions } from "../../components/EditorActions";
import { InlineNotice } from "../../components/InlineNotice";
import { MergePrioritySelect } from "./MergePrioritySelect";
import { useFieldPriorityActions } from "./useFieldPriorityActions";
import { noRules, switchTemplate } from "./fieldPriority";
import { configName, configPath, fileName } from "./configNames";
import { useMergePreview } from "../preview/useMergePreview";
import type { Bootstrap, ConfigDraft, ConfigEntry } from "../../types";
import { useI18n } from "../../theme";

export function ConfigEditor({ entry, draft, data, disabled, onChange,
  onSave, onPreview, onDelete, onForget, onRemoveAlias }: {
  entry: ConfigEntry; draft: ConfigDraft | null; data: Bootstrap; disabled: boolean;
  onChange: (draft: ConfigDraft) => void;
  onSave: () => void; onDelete: () => void;
  onPreview: () => void;
  onRemoveAlias: (name: string) => void;
  onForget: () => void;
}) {
  const { t } = useI18n();
  const templates = data.state.templates.filter((template) => template.kind === entry.kind);
  const selected = templates.find((template) => template.id === draft?.templateId);
  const mergePriority = draft?.mergePriority ?? "current";
  const priorityOverrides = draft?.priorityOverrides ?? noRules;
  // 用本次打开的正文识别用户编辑，切换绑定产生的已有差异无需提示。
  const merged = useMergePreview({
    kind: entry.kind, content: draft?.content ?? "", template: selected?.content ?? null,
    originalContent: draft?.originalContent ?? null,
    templateId: selected?.id ?? null, configId: entry.id, mergePriority, priorityOverrides,
    revision: data.state.revision,
  });
  const priority = useFieldPriorityActions({
    locations: merged.locations, overwrittenPaths: merged.overwrittenPaths, activeRules: merged.activeRules,
    rules: priorityOverrides, fallback: mergePriority, disabled: disabled || !selected,
    onChange: (rules) => { if (draft) onChange({ ...draft, priorityOverrides: rules }); },
  });
  const filename = draft && fileName(configPath(entry, draft.name));
  const originalName = configName(entry);
  const mac = data.profileShell === "zsh";
  const needsMigration = mac && entry.aliases.length > 0;
  // 与后端改名规则一致，共用同一文件的备用命令只更新路径。
  const commands = entry.aliases.map((alias) => {
    if (!draft || draft.name === originalName) return alias;
    const start = alias.indexOf("-") + 1;
    if (entry.aliases.length > 1 && alias.slice(start).toLowerCase() !== originalName.toLowerCase()) return alias;
    return alias.slice(0, start) + draft.name;
  });
  // macOS 的命令归属由启动器确认，区分文件名预览和已存在的 PowerShell 入口。
  const filenameHint = mac
    ? t("保存文件名：{filename}。命令由 cli-auto 注册和启动。", { filename: filename || "" })
    : t("保存文件名：{filename}；命令：{commands}", { filename: filename || "",
      commands: commands.join(" / ") || t("无关联命令") });
  return <div className="form-section">
    {/* 别名标题及产品标签已在列表中呈现，右侧直接显示文件与编辑控件。 */}
    <p className="file-path" title={entry.path}>{entry.path}</p>
    <InlineNotice messages={[entry.error, ...(draft?.notices ?? [])]} tone="error" />
    {draft && <>
      <div className="form-row">
        <label>{t("文件名称后缀")}<input value={draft.name} disabled={disabled || needsMigration}
          placeholder={t("支持中文、字母、数字、点、短横线、下划线")}
          onChange={(e) => onChange({ ...draft, name: e.target.value })} /></label>
      </div>
      <p className="field-hint muted" title={filenameHint}>{filenameHint}</p>
      <div className="binding-row">
        <label className="check"><input type="checkbox" checked={!!draft.templateId} disabled={disabled || !templates.length}
          onChange={(e) => onChange({ ...draft, ...switchTemplate(draft, e.target.checked ? templates[0].id : null) })} />{t("应用通用配置")}</label>
        <select aria-label={t("选择通用配置")} value={draft.templateId || ""} disabled={disabled}
          onChange={(e) => onChange({ ...draft, ...switchTemplate(draft, e.target.value || null) })}>
          {/* 选择项只显示通用配置名称，不展示内部同步版本。 */}
          <option value="">{t("不应用通用配置")}</option>{templates.map((template) => <option value={template.id} key={template.id}>{template.name}</option>)}
        </select>
        {/* 新选择绑定默认应用通用值，持续同步由绑定开关控制。 */}
        <MergePrioritySelect value={draft.mergePriority} disabled={disabled || !draft.templateId}
          onChange={(mergePriority) => onChange({ ...draft, mergePriority })} />
      </div>
      {/* 差异直接装饰唯一的原文编辑器，不再在其下方重复渲染完整代码。 */}
      <CodeEditor key={entry.id} kind={entry.kind} value={draft.content}
        onReady={(view) => { priority.editor.current = view; }}
        readOnly={disabled} onChange={(content) => onChange({ ...draft, content, originalContent: merged.originalContent })}
        diff={selected ? { ...merged, lineActions: priority.lineActions } : undefined} />
      <EditorActions editor={priority.editor} kind={entry.kind} draft={draft} disabled={disabled}
        onSave={onSave} onPreview={onPreview} />
    </>}
    {!needsMigration && <section className="file-actions">
      <h3>{t(mac ? "配置文件操作" : "别名与文件操作")}</h3>
      {!mac && entry.aliases.map((alias) => <button key={alias} disabled={disabled} className="danger-outline"
        onClick={() => onRemoveAlias(alias)}>{t("仅移除 {alias}", { alias })}</button>)}
      {mac || entry.error || !draft || draft.notices.length > 0 ? <button className="danger-outline"
        disabled={disabled} onClick={onForget}>{t("移除管理记录")}</button> : null}
      {entry.hash && !entry.error && <button className="danger" disabled={disabled} onClick={onDelete}>
        {t(mac ? "删除配置源文件" : "真实删除此文件及所有关联别名")}</button>}
    </section>}
  </div>;
}
