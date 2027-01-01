import { useRef } from "react";
import { EditorSelection } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { CodeEditor } from "../../components/CodeEditor";
import { EditorActions } from "../../components/EditorActions";
import type { OrphanedBinding, TemplateDraft } from "../../types";
import { useI18n } from "../../theme";

// macOS WebView 聚焦时可能先滚回旧光标。按下时锁定位置，只有真实拖动才计算另一端。
const macTemplateSelection = EditorView.mouseSelectionStyle.of((view, start) => {
  if (start.button !== 0 || start.detail !== 1 || start.shiftKey || start.metaKey || start.altKey || start.ctrlKey) return null;
  const origin = view.posAndSideAtCoords({ x: start.clientX, y: start.clientY }, false);
  let anchor = origin.pos;
  const scroller = view.scrollDOM;
  const column = view.dom.closest<HTMLElement>(".editor-column");
  const top = scroller.scrollTop;
  const columnTop = column?.scrollTop;
  return {
    get(event) {
      if (event === start) {
        if (scroller.scrollTop !== top) scroller.scrollTop = top;
        if (column && columnTop !== undefined && column.scrollTop !== columnTop) column.scrollTop = columnTop;
        return EditorSelection.create([EditorSelection.cursor(anchor, origin.assoc)]);
      }
      const head = view.posAndSideAtCoords({ x: event.clientX, y: event.clientY }, false);
      return EditorSelection.single(anchor, head.pos);
    },
    update(update) {
      if (update.docChanged) anchor = update.changes.mapPos(anchor);
    },
  };
});

export function TemplateEditor({ draft, references, orphaned, disabled, macOS, onChange,
  onSave, onPreview, onDelete, onCopy, onRemoveOrphan }: {
  draft: TemplateDraft; references: number; disabled: boolean; macOS: boolean;
  orphaned: OrphanedBinding[];
  onChange: (draft: TemplateDraft) => void;
  onSave: () => void; onDelete: () => void; onCopy: () => void;
  onPreview: () => void;
  onRemoveOrphan: (binding: OrphanedBinding) => void;
}) {
  const { t } = useI18n();
  const editor = useRef<EditorView | null>(null);
  return <div className="form-section">
    <div className="section-title"><div><h2>{t("编辑通用配置")}</h2></div>
      {/* 与侧栏使用统一绑定计数文案，包含历史失效引用。 */}
      <span className="tag">{draft.id ? t("{count} 份绑定", { count: references }) : t("新建草稿")}</span></div>
    <label>{t("通用配置名称")}<input value={draft.name} disabled={disabled} maxLength={120}
      onChange={(e) => onChange({ ...draft, name: e.target.value })} placeholder={t("为这组配置起一个名称")} /></label>
    <CodeEditor kind={draft.kind} value={draft.content}
      extensions={macOS ? macTemplateSelection : undefined}
      onReady={(view) => { editor.current = view; }}
      readOnly={disabled} onChange={(content) => onChange({ ...draft, content })} />
    <EditorActions editor={editor} kind={draft.kind} draft={draft} disabled={disabled}
      onSave={onSave} onPreview={onPreview} />
    {/* 模板专属操作置于下方，正文编辑操作栏与别名配置保持一致。 */}
    <section className="file-actions">
      <h3>{t("模板操作")}</h3>
      <button type="button" disabled={disabled} onClick={onCopy}>{t("另存为新模板")}</button>
      {/* 引用不再禁用删除；后端在同一事务内清理全部绑定，点击后先核对删除预览。 */}
      {draft.id && <button type="button" className="danger-outline" disabled={disabled}
        title={t("删除此通用配置并清理 {count} 份绑定，保留别名源文件", { count: references })} onClick={onDelete}>{t("删除模板")}</button>}
    </section>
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
