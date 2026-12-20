import { useEffect, useLayoutEffect, useMemo, useRef } from "react";
import { EditorView, type ViewUpdate } from "@codemirror/view";
import { Compartment, EditorState, type Extension } from "@codemirror/state";
import { useTheme } from "../theme";
import { InlineNotice } from "./InlineNotice";
import { editorSetup, type EditorLanguage } from "./editorSetup";
import { editorTheme } from "./editorTheme";
import { buildLineDiff } from "../features/preview/lineDiff";
import { compactTomlDiff } from "../features/preview/compactTomlDiff";
import { createInlineDiffDecorations, inlineDiffField, setInlineDiff } from "../features/preview/inlineDiff";
import type { LineActions } from "../features/preview/priorityHint";
import type { FieldLocations } from "../types";
import { refreshSearchLanguage, searchPhrases } from "./editorSearch";

const noExtensions: Extension = [];

interface Props {
  value: string;
  kind: EditorLanguage;
  onChange?: (value: string) => void;
  readOnly?: boolean;
  label?: string;
  extensions?: Extension;
  onReady?: (view: EditorView | null) => void;
  onUpdate?: (update: ViewUpdate) => void;
  diff?: {
    after: string | null;
    originalContent?: string | null;
    locations?: FieldLocations | null;
    lineActions?: LineActions;
    loading: boolean;
    error: string;
  };
}

export function CodeEditor({ value, kind, onChange, readOnly = false, label,
  extensions = noExtensions, onReady, onUpdate, diff }: Props) {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  const callback = useRef(onChange);
  const initialValue = useRef(value);
  const syncing = useRef(false);
  const readOnlyCompartment = useRef(new Compartment());
  const extraCompartment = useRef(new Compartment());
  const themeCompartment = useRef(new Compartment());
  const languageCompartment = useRef(new Compartment());
  // 回调和扩展通过引用与隔舱更新，不因差异重算销毁编辑器或丢失搜索、选区。
  const extra = useRef(extensions);
  const ready = useRef(onReady);
  const updated = useRef(onUpdate);
  extra.current = extensions;
  ready.current = onReady;
  updated.current = onUpdate;
  const { theme, language, t } = useTheme();
  const editorLabel = label ?? t("配置编辑器");
  const languageExtension = [
    EditorState.phrases.of(language === "zh" ? searchPhrases : {}),
    EditorView.contentAttributes.of({ "aria-label": editorLabel, tabindex: "0" }),
  ];
  const initialLanguage = useRef(languageExtension);
  const previousLanguage = useRef(language);
  initialLanguage.current = languageExtension;
  const dark = theme === "dark";
  // 创建时读取最新主题，主题变化本身不再触发编辑器销毁。
  const initialDark = useRef(dark);
  initialDark.current = dark;
  // 只计算当前输入对应的差异；加载或失败时保持原文可编辑，不沿用旧结果。
  const result = useMemo(() => {
    if (!diff || diff.loading || diff.error || diff.after === null) return { lines: null, compact: undefined, error: "" };
    try {
      const lines = buildLineDiff(value, diff.after);
      // 只投影已删除标题且正文完整重复的 TOML 节，不改动草稿与真实合并结果。
      const compact = kind === "codex" && diff.originalContent != null && diff.locations
        ? compactTomlDiff(diff.originalContent, value, lines, diff.locations) : undefined;
      return { lines, compact, error: "" };
    }
    catch (failure) { return { lines: null, compact: undefined, error: String(failure) }; }
  }, [value, kind, diff?.after, diff?.originalContent, diff?.locations, diff?.loading, diff?.error]);
  const diffError = diff?.error || result.error;
  callback.current = onChange;
  initialValue.current = value;

  // 切换配置时在绘制前挂载新编辑器，避免显示一帧空白容器。
  useLayoutEffect(() => {
    if (!host.current) return;
    const editor = new EditorView({
      doc: initialValue.current,
      parent: host.current,
      extensions: [
        editorSetup(kind),
        themeCompartment.current.of(editorTheme(initialDark.current)),
        inlineDiffField,
        extraCompartment.current.of(extra.current),
        readOnlyCompartment.current.of([
          EditorView.editable.of(!readOnly),
          EditorState.readOnly.of(readOnly),
        ]),
        // 只读原文同样可聚焦，确保双栏左侧能使用 Ctrl+F，而不会开放正文修改。
        languageCompartment.current.of(initialLanguage.current),
        EditorView.updateListener.of((update) => {
          if (update.docChanged && !syncing.current) callback.current?.(update.state.doc.toString());
          updated.current?.(update);
        }),
      ],
    });
    view.current = editor;
    const notify = ready.current;
    notify?.(editor);
    return () => { notify?.(null); view.current = null; editor.destroy(); };
  }, [kind]);

  useEffect(() => {
    // 语言与可访问名称走隔舱更新，不因翻译变化销毁撤销历史、选区或搜索状态。
    const editor = view.current;
    if (!editor) return;
    editor.dispatch({ effects: languageCompartment.current.reconfigure([
      EditorState.phrases.of(language === "zh" ? searchPhrases : {}),
      EditorView.contentAttributes.of({ "aria-label": editorLabel, tabindex: "0" }),
    ]) });
    if (previousLanguage.current !== language) refreshSearchLanguage(editor);
    previousLanguage.current = language;
  }, [language, editorLabel, kind]);

  useEffect(() => {
    // 只替换主题扩展，保留正文、撤销历史、选区、滚动位置及查找面板。
    view.current?.dispatch({ effects: themeCompartment.current.reconfigure(editorTheme(dark)) });
  }, [dark, kind]);

  // 扩展与正文同步更新，避免预览错位。
  useLayoutEffect(() => {
    view.current?.dispatch({ effects: extraCompartment.current.reconfigure(extensions) });
  }, [extensions, kind]);

  useEffect(() => {
    const editor = view.current;
    if (!editor) return;
    // 加载态只更新编辑权限，不销毁编辑器实例，避免 busy 状态变化造成视觉闪烁。
    editor.dispatch({
      effects: readOnlyCompartment.current.reconfigure([
        EditorView.editable.of(!readOnly),
        EditorState.readOnly.of(readOnly),
      ]),
    });
  }, [readOnly, kind]);

  useLayoutEffect(() => {
    const editor = view.current;
    if (editor && !editor.state.doc.eq(editor.state.toText(value))) {
      syncing.current = true;
      try { editor.dispatch({ changes: { from: 0, to: editor.state.doc.length, insert: value } }); }
      finally { syncing.current = false; }
    }
  }, [value, kind]);

  useLayoutEffect(() => {
    const editor = view.current;
    if (!editor) return;
    // 按编辑器规范化后的文本核对基线，兼容 Windows CRLF，且不把预览行写入文档。
    const lines = editor.state.doc.eq(editor.state.toText(value)) ? result.lines : null;
    editor.dispatch({ effects: setInlineDiff.of(createInlineDiffDecorations(editor.state, lines ?? [], t, diff?.lineActions, result.compact)) });
  }, [value, result.lines, result.compact, diff?.lineActions, kind, t, dark]);

  return <div className="code-editor-shell" aria-busy={diff?.loading}>
    {/* 移除共享配置说明栏，仅在差异运算真实失败时保留错误。 */}
    <InlineNotice messages={[diffError]} tone="error" />
    <div className="code-editor" ref={host} />
  </div>;
}
