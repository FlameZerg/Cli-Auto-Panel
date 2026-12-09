import { useEffect, useRef, useState } from "react";
import { isolateHistory } from "@codemirror/commands";
import { Transaction } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { CodeEditor } from "../../components/CodeEditor";
import { InlineNotice } from "../../components/InlineNotice";
import type { OrphanedBinding, TemplateDraft } from "../../types";
import { useI18n } from "../../theme";

export function TemplateEditor({ draft, references, orphaned, disabled, onChange,
  onSave, onPreview, onDelete, onCopy, onRemoveOrphan }: {
  draft: TemplateDraft; references: number; disabled: boolean;
  orphaned: OrphanedBinding[];
  onChange: (draft: TemplateDraft) => void;
  onSave: () => void; onDelete: () => void; onCopy: () => void;
  onPreview: () => void;
  onRemoveOrphan: (binding: OrphanedBinding) => void;
}) {
  const { t } = useI18n();
  const editor = useRef<EditorView | null>(null);
  const latest = useRef({ draft, disabled });
  const running = useRef(false);
  const [formatting, setFormatting] = useState(false);
  const [formatError, setFormatError] = useState("");
  latest.current = { draft, disabled };

  // 编辑或切换草稿后清除旧语法诊断，避免错误提示指向已经变更的正文。
  useEffect(() => { setFormatError(""); }, [draft]);

  async function alignContent() {
    const view = editor.current;
    if (disabled || running.current || !view || view.state.readOnly) return;
    const sourceDraft = draft;
    const sourceDoc = view.state.doc;
    const source = sourceDoc.toString();
    // 同时核对草稿身份和编辑器正文，异步加载后不覆盖新输入、切换或保存的结果。
    const isCurrent = () => editor.current === view && latest.current.draft === sourceDraft
      && !latest.current.disabled && !view.state.readOnly && view.state.doc === sourceDoc;
    running.current = true;
    setFormatting(true);
    setFormatError("");
    try {
      const { formatConfig } = await import("../../components/editorFormatting");
      const content = await formatConfig(sourceDraft.kind, source);
      if (!isCurrent()) return;
      if (content !== source) {
        // 格式化单独形成一次撤销操作，正文变化沿用编辑器原有的草稿更新回调。
        view.dispatch({
          changes: { from: 0, to: sourceDoc.length, insert: content },
          annotations: [isolateHistory.of("full"), Transaction.userEvent.of("input.format")],
        });
      }
      view.focus();
    } catch (failure) {
      if (isCurrent()) setFormatError(t("自动对齐失败：{error}", { error: String(failure) }));
    } finally {
      running.current = false;
      setFormatting(false);
    }
  }

  return <div className="form-section">
    <div className="section-title"><div><h2>{t("编辑通用配置")}</h2></div>
      {/* 与侧栏使用统一绑定计数文案，包含历史失效引用。 */}
      <span className="tag">{draft.id ? t("{count} 份绑定", { count: references }) : t("新建草稿")}</span></div>
    <label>{t("通用配置名称")}<input value={draft.name} disabled={disabled} maxLength={120}
      onChange={(e) => onChange({ ...draft, name: e.target.value })} placeholder={t("为这组配置起一个名称")} /></label>
    <CodeEditor kind={draft.kind} value={draft.content}
      onReady={(view) => { editor.current = view; }}
      readOnly={disabled} onChange={(content) => onChange({ ...draft, content })} />
    <InlineNotice messages={[formatError]} tone="error" />
    <div className="actions"><button className="primary" disabled={disabled || !draft.name.trim()} onClick={onSave}>{t("保存并同步")}</button>
      <button disabled={disabled || !draft.name.trim()} onClick={onPreview}>{t("查看差异")}</button>
      {/* 对齐仅修改当前草稿，空白正文和处理中禁用按钮，不要求先填写模板名。 */}
      <button type="button" disabled={disabled || formatting || !draft.content.trim()}
        aria-busy={formatting} onClick={() => { void alignContent(); }}>{t(formatting ? "正在对齐…" : "自动对齐")}</button>
      <button disabled={disabled} onClick={onCopy}>{t("另存为新模板")}</button>
      {/* 引用不再禁用删除；后端在同一事务内清理全部绑定，点击后先核对删除预览。 */}
      {draft.id && <button className="danger-outline" disabled={disabled}
        title={t("删除此通用配置并清理 {count} 份绑定，保留别名源文件", { count: references })} onClick={onDelete}>{t("删除模板")}</button>}</div>
    {orphaned.length > 0 && <section className="file-actions">
      <h3>{t("失去入口的绑定")}</h3>
      {orphaned.map((binding) => {
        const filename = binding.filename ?? t("原文件名不可用");
        return <div key={binding.configId} className="history-row">
          <strong>{filename}</strong>
          <button className="danger-outline" disabled={disabled}
            aria-label={t("移除 {filename} 的绑定", { filename })}
            onClick={() => onRemoveOrphan(binding)}>{t("移除绑定")}</button>
        </div>;
      })}
    </section>}
  </div>;
}
