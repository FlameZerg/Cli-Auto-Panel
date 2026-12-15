import { useEffect, useRef, useState } from "react";
import { CodeEditor } from "../../components/CodeEditor";
import { MergePrioritySelect } from "./MergePrioritySelect";
import { useFieldPriority } from "./FieldPriorityControl";
import { noRules, switchTemplate } from "./fieldPriority";
import { configFilename } from "./configNames";
import { useMergePreview } from "../preview/useMergePreview";
import { api } from "../../api";
import type { BindingDraft, Bootstrap, Change, Kind } from "../../types";
import { useI18n } from "../../theme";

interface Props {
  kind: Kind;
  data: Bootstrap;
  disabled: boolean;
  onSubmit: (change: Change) => void;
  onDirty: () => void;
  onError: (error: unknown) => void;
}

export function CreateAliasForm({ kind, data, disabled, onSubmit, onDirty, onError }: Props) {
  const { t } = useI18n();
  const [name, setName] = useState("");
  // 新建只复制正文，规则在这份草稿内按模板单独维护。
  const [binding, setBinding] = useState<BindingDraft>(() => ({
    templateId: null, mergePriority: "template", priorityOverrides: noRules, prioritiesByTemplate: new Map(),
  }));
  const { templateId, mergePriority, priorityOverrides } = binding;
  const [originalContent, setOriginalContent] = useState<string | null>(kind === "codex" ? "" : "{}\n");
  const [content, setContent] = useState(originalContent ?? "");
  const [sourceId, setSourceId] = useState("");
  const [copying, setCopying] = useState(false);
  const copySequence = useRef(0);
  useEffect(() => () => { copySequence.current += 1; }, []);
  const templates = data.state.templates.filter((t) => t.kind === kind);
  const selected = templates.find((t) => t.id === templateId);
  // 新建表单也保留未合并草稿，避免反复切换模板后累积旧片段或无法取消应用。
  const merged = useMergePreview({
    kind, content, originalContent, template: selected?.content ?? null, mergePriority,
    templateId, priorityOverrides, revision: data.state.revision,
  });
  const priority = useFieldPriority({
    locations: merged.locations, overwrittenPaths: merged.overwrittenPaths, activeRules: merged.activeRules,
    rules: priorityOverrides, fallback: mergePriority, disabled: disabled || copying || !selected,
    onChange: (rules) => change(() => setBinding({ ...binding, priorityOverrides: rules })),
  });
  const entries = data.inventory.configs.filter((c) => c.kind === kind && !c.error);
  // 路径提示使用后端实际目录，并统一末尾分隔符以兼容环境变量覆盖。
  const root = (kind === "codex" ? data.codexRoot : data.claudeRoot).replace(/[\\/]+$/, "");
  const suffix = name.trim() || t("<名称>");
  const filename = configFilename({ kind }, suffix);
  const change = (action: () => void) => { onDirty(); action(); };
  async function copySource() {
    if (!sourceId || disabled || copying) return;
    const sequence = ++copySequence.current;
    setCopying(true);
    try {
      const document = await api.readConfig(sourceId);
      if (sequence === copySequence.current) {
        // 复制来的正文作为新起点，后续手动修改才触发覆盖提示。
        setOriginalContent(document.notices.length ? null : document.content);
        setContent(document.content);
        onDirty();
      }
    } catch (error) { if (sequence === copySequence.current) onError(error); }
    finally { if (sequence === copySequence.current) setCopying(false); }
  }
  return (
    <div className="form-section">
      <div className="section-title"><div><h2>{t("新建别名配置")}</h2></div>
        <span className="tag">{kind === "codex" ? "TOML" : "JSON"}</span></div>
      <div className="form-row create-binding">
        <label>{t("名称后缀")}<input value={name} disabled={disabled || copying} placeholder={t("支持中文、字母、数字、点、短横线、下划线")}
          onChange={(e) => change(() => setName(e.target.value))} /></label>
        <label>{t("通用配置")}<select value={templateId || ""} disabled={disabled || copying}
          onChange={(e) => change(() => setBinding(switchTemplate(binding, e.target.value || null)))}>
          <option value="">{t("不应用")}</option>{templates.map((template) => <option key={template.id} value={template.id}>{template.name}</option>)}
        </select></label>
        {/* 新建与编辑共用合并选择，不改变持续同步的绑定关系。 */}
        <label>{t("合并优先级")}<MergePrioritySelect value={mergePriority} disabled={disabled || copying || !templateId}
          onManage={priority.open} ruleCount={priorityOverrides.length}
          onChange={(value) => change(() => setBinding({ ...binding, mergePriority: value }))} /></label>
        {priority.control}
      </div>
      {/* 目标路径属于表单辅助信息，不进入警告和错误消息组件。 */}
      <p className="file-path">{t("将创建 {path}", { path: `${root}\\${filename}` })}</p>
      <section className="copy-source">
        <h3>{t("从已有配置复制")}</h3>
        <select aria-label={t("选择已有文件")} value={sourceId} disabled={disabled || copying} onChange={(e) => setSourceId(e.target.value)}>
          <option value="">{t("选择已有文件")}</option>{entries.map((c) => <option key={c.id} value={c.id}>{c.aliases.join(" / ") || c.path}</option>)}
        </select>
        <button disabled={disabled || copying || !sourceId} onClick={() => void copySource()}>
          {t(copying ? "读取中…" : "复制到草稿")}</button>
      </section>
      <label>{t("个别配置")}</label>
      {/* 与已有配置页共用内联差异，预览内容不混入新建文件的原始草稿。 */}
      <CodeEditor value={content} kind={kind} readOnly={disabled || copying}
        onReady={(view) => { priority.editor.current = view; }}
        onChange={(value) => change(() => {
          setOriginalContent(merged.originalContent);
          setContent(value);
        })}
        diff={selected ? { ...merged, lineActions: priority.lineActions } : undefined} />
      <button className="primary" disabled={disabled || copying || !name.trim()}
        onClick={() => onSubmit({ type: "createAlias", kind, name: name.trim(), content,
          templateId, mergePriority, priorityOverrides })}>{t("新建文件并注册别名")}</button>
    </div>
  );
}
