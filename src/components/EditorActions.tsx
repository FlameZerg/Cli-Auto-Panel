import { useEffect, useRef, useState, type RefObject } from "react";
import { isolateHistory } from "@codemirror/commands";
import { Transaction } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { InlineNotice } from "./InlineNotice";
import { useI18n } from "../theme";
import type { Kind } from "../types";

// 两类配置共用操作栏和格式化事务，避免文案、撤销及草稿保护规则出现差异。
export function EditorActions({ editor, kind, draft, disabled, onSave, onPreview }: {
  editor: RefObject<EditorView>;
  kind: Kind;
  draft: { name: string; content: string };
  disabled: boolean;
  onSave: () => void;
  onPreview: () => void;
}) {
  const { t } = useI18n();
  const latest = useRef({ draft, disabled, kind });
  const running = useRef(false);
  const [formatting, setFormatting] = useState(false);
  const [formatError, setFormatError] = useState("");
  latest.current = { draft, disabled, kind };

  // 编辑或切换草稿后清除旧语法诊断，避免错误提示指向已经变更的正文。
  useEffect(() => { setFormatError(""); }, [draft, kind]);

  async function alignContent() {
    const view = editor.current;
    if (disabled || running.current || !view || view.state.readOnly) return;
    const sourceDraft = draft;
    const sourceDoc = view.state.doc;
    const source = sourceDoc.toString();
    // 同时核对草稿、类型和编辑器正文，异步完成后不覆盖新输入、切换或保存的结果。
    const isCurrent = () => editor.current === view && latest.current.draft === sourceDraft
      && latest.current.kind === kind && !latest.current.disabled
      && !view.state.readOnly && view.state.doc === sourceDoc;
    running.current = true;
    setFormatting(true);
    setFormatError("");
    try {
      const { formatConfig } = await import("./editorFormatting");
      const content = await formatConfig(kind, source);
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

  const cannotSave = disabled || !draft.name.trim();
  return <>
    <InlineNotice messages={[formatError]} tone="error" />
    <div className="actions">
      <button type="button" className="primary" disabled={cannotSave} onClick={onSave}>{t("保持并同步")}</button>
      <button type="button" disabled={cannotSave} onClick={onPreview}>{t("查看差异")}</button>
      {/* 对齐仅修改当前草稿，空白正文和处理中禁用按钮，不要求先填写名称。 */}
      <button type="button" disabled={disabled || formatting || !draft.content.trim()}
        aria-busy={formatting} onClick={() => { void alignContent(); }}>{t(formatting ? "正在对齐…" : "自动对齐")}</button>
    </div>
  </>;
}
