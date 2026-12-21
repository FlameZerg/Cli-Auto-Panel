import { StateEffect, StateField, type EditorState, type Range } from "@codemirror/state";
import { Decoration, EditorView, WidgetType, type DecorationSet } from "@codemirror/view";
import type { DiffLine } from "./lineDiff";
import { priorityHints, type LineActions } from "./priorityHint";
import type { CompactAddedBlock } from "./compactTomlDiff";
import type { Translator } from "../../locales";

export const setInlineDiff = StateEffect.define<DecorationSet>();

// 块级预览通过状态字段直接提供，允许 CodeMirror 正确计算同一滚动区域的高度。
export const inlineDiffField = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update: (decorations, transaction) => {
    const replacement = transaction.effects.find((effect) => effect.is(setInlineDiff));
    if (replacement?.is(setInlineDiff)) return replacement.value;
    // 原文变化立即移除旧差异，等待当前输入对应的后端结果，避免展示错位或过期预览。
    return transaction.docChanged ? Decoration.none : decorations;
  },
  provide: (field) => EditorView.decorations.from(field),
});

class AddedLinesWidget extends WidgetType {
  constructor(readonly lines: readonly DiffLine[], readonly t: Translator,
    readonly overwrittenAddedLines: ReadonlySet<number>) { super(); }

  eq(other: AddedLinesWidget) {
    return this.t === other.t && this.lines.length === other.lines.length && this.lines.every((line, index) => {
      const next = other.lines[index];
      return line.text === next.text && line.afterLine === next.afterLine && line.noNewline === next.noNewline
        && this.overwrittenAddedLines.has(line.afterLine ?? -1) === other.overwrittenAddedLines.has(next.afterLine ?? -1);
    });
  }

  toDOM() {
    const block = document.createElement("div");
    block.className = "cm-diff-added-block";
    block.contentEditable = "false";
    for (const line of this.lines) {
      const row = document.createElement("div");
      const overwritten = this.overwrittenAddedLines.has(line.afterLine ?? -1);
      row.className = overwritten
        ? "cm-diff-added-line cm-diff-overwritten-line" : "cm-diff-added-line";
      // 无障碍说明放在行上，不再为加号创建占据正文宽度的独立列。
      row.setAttribute("aria-label", overwritten ? this.t("点击使用后，此处内容将被替换或移除。")
        : this.t("新增，第 {line} 行", { line: line.afterLine ?? "" }));
      const text = document.createElement("span");
      text.className = "cm-diff-added-text";
      // 仅以文本插入配置内容，避免将外部配置解释为 HTML。
      text.textContent = line.text || " ";
      row.append(text);
      if (line.noNewline) {
        const marker = document.createElement("span");
        marker.className = "cm-diff-no-newline";
        marker.textContent = this.t(" ↵（末行无换行）");
        row.append(marker);
      }
      block.append(row);
    }
    return block;
  }
}

export function createInlineDiffDecorations(state: EditorState, lines: readonly DiffLine[], t: Translator,
  actions?: LineActions, compact?: ReadonlyMap<DiffLine, CompactAddedBlock>): DecorationSet {
  const ranges: Range<Decoration>[] = [];
  const priority = actions ? priorityHints(lines, actions, t) : undefined;
  for (let index = 0; index < lines.length;) {
    const line = lines[index];
    if (line.kind === "add") {
      const start = index;
      while (index < lines.length && lines[index].kind === "add") index += 1;
      // 优先锚定到变更块前的原文；后续没有相等行时也不会把中间新增错误放到文档末尾。
      const restored = compact?.get(line);
      const previous = lines.slice(0, start).reverse().find((candidate) => candidate.beforeLine !== null);
      const previousLine = previous?.beforeLine ?? 0;
      const anchor = restored?.beforeLine
        ?? (previous ? (previous.kind === "remove" ? previousLine : previousLine + 1) : 1);
      const beforeLine = anchor <= state.doc.lines;
      const position = beforeLine ? state.doc.line(anchor).from : state.doc.length;
      // 操作独立放在整个区段之前，不再插入节标题与内容之间。
      const hint = priority?.hints.get(line);
      if (hint) ranges.push(Decoration.widget({ widget: hint, block: true, side: beforeLine ? -3 : 1 }).range(position));
      ranges.push(Decoration.widget({
        widget: new AddedLinesWidget(restored ? [restored.heading] : lines.slice(start, index), t,
          priority?.overwrittenAddedLines ?? new Set<number>()),
        block: true, side: beforeLine ? -2 : 2,
      }).range(position));
      continue;
    }
    if (line.kind === "remove") {
      const position = line.beforeLine === null ? state.doc.length : state.doc.line(line.beforeLine).from;
      const hint = priority?.hints.get(line);
      if (hint) ranges.push(Decoration.widget({ widget: hint, block: true, side: -3 }).range(position));
      ranges.push(Decoration.line({ attributes: {
        class: "cm-diff-removed-line",
        "data-no-newline": String(line.noNewline),
        "data-newline-label": t(" ↵（末行无换行）"),
        title: t("合并后删除的原文") + (line.noNewline ? t(" ↵（末行无换行）") : ""),
      } }).range(position));
    }
    index += 1;
  }
  return Decoration.set(ranges, true);
}
