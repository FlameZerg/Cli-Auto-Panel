import { EditorView, WidgetType } from "@codemirror/view";
import type { Translator } from "../../locales";
import type { FieldLocations } from "../../types";
import { indexLines } from "../aliases/fieldLocations";
import { fieldKey, fieldLabel, type FieldPath } from "../aliases/fieldPriority";
import type { DiffLine } from "./lineDiff";

export interface LineActions {
  locations: FieldLocations;
  overwrittenPaths: readonly FieldPath[];
  useCurrent: (paths: readonly FieldPath[]) => void;
}

export interface PriorityHints {
  hints: ReadonlyMap<DiffLine, PriorityHint>;
  overwrittenAddedLines: ReadonlySet<number>;
}

interface PriorityTarget {
  path: FieldPath;
  deleted: boolean;
  showPath: boolean;
}

const tableHeadingPattern = /^\s*\[(?!\[).+\]\s*(?:#.*)?$/u;
const arrayTableHeadingPattern = /^\s*\[\[.+\]\]\s*(?:#.*)?$/u;

function isTableHeading(line: DiffLine, fields: FieldLocations["after"]) {
  const number = line.afterLine;
  return number !== null && tableHeadingPattern.test(line.text)
    && !fields.some((field) => field.startLine <= number && number <= field.endLine);
}

function isTableBoundary(line: DiffLine, fields: FieldLocations["after"]) {
  if (isTableHeading(line, fields)) return true;
  const number = line.afterLine;
  return number !== null && arrayTableHeadingPattern.test(line.text)
    && fields.some((field) => field.array && field.startLine === number);
}

function markRemovedTableSections(lines: readonly DiffLine[], fields: FieldLocations["after"],
  targeted: ReadonlySet<string>, targetsAt: Map<DiffLine, PriorityTarget[]>, overwrittenAddedLines: Set<number>) {
  const boundaries = lines.filter((line) => isTableBoundary(line, fields));
  for (let index = 0; index < boundaries.length; index += 1) {
    const heading = boundaries[index];
    if (heading.kind !== "add" || !isTableHeading(heading, fields) || heading.afterLine === null) continue;
    const startLine = heading.afterLine;
    const endLine = boundaries[index + 1]?.afterLine ?? Number.POSITIVE_INFINITY;
    const sectionFields = fields.filter((field) => startLine < field.startLine && field.startLine < endLine);
    const sectionKeys = new Set(sectionFields.map((field) => fieldKey(field.path)));
    if (!sectionKeys.size || !Array.from(sectionKeys).every((key) => targeted.has(key))) continue;

    const sectionTargets = new Map<string, PriorityTarget>();
    for (const [line, targets] of targetsAt) {
      const remaining = targets.filter((target) => {
        const key = fieldKey(target.path);
        if (!sectionKeys.has(key)) return true;
        sectionTargets.set(key, target);
        return false;
      });
      if (remaining.length) targetsAt.set(line, remaining);
      else targetsAt.delete(line);
    }
    targetsAt.set(heading, Array.from(sectionTargets.values()));

    // 整张表都会被移除时，表头与它带入的空行也使用删除色表示。
    for (const line of lines) {
      if (line.kind === "add" && line.afterLine !== null && startLine <= line.afterLine && line.afterLine < endLine
        && (line.afterLine === startLine || !line.text.trim())) {
        overwrittenAddedLines.add(line.afterLine);
      }
    }
  }
}

// 一条规则对应一个语义值；整个连续差异区段共享最上方的操作，包括节标题和空行。
export function priorityHints(lines: readonly DiffLine[], actions: LineActions, t: Translator): PriorityHints {
  const { current, after } = actions.locations;
  const pending = new Set(actions.overwrittenPaths.map(fieldKey));
  const present = new Set(current.map((field) => fieldKey(field.path)));
  const targetsAt = new Map<DiffLine, PriorityTarget[]>();
  // 优先标记原文。删除后被补回或数组仅增加元素时，定位到对应的绿色差异上方。
  for (const side of ["remove", "add"] as const) {
    if (!pending.size) break;
    const fieldsAt = indexLines(side === "remove" ? current : after);
    for (const line of lines) {
      if (line.kind !== side) continue;
      const number = side === "remove" ? line.beforeLine : line.afterLine;
      if (number === null) continue;
      const fields = fieldsAt(number);
      const paths = fields.filter((path) => pending.delete(fieldKey(path)));
      if (paths.length) {
        targetsAt.set(line, paths.map((path) => ({
          path, deleted: !present.has(fieldKey(path)), showPath: fields.length > 1,
        })));
      }
      if (!pending.size) break;
    }
  }

  // 被提示覆盖的字段在合并结果中的新增行，点击“使用”后会被当前配置替换。
  const targeted = new Set(Array.from(targetsAt.values()).flatMap((targets) => targets.map(({ path }) => fieldKey(path))));
  const overwrittenAddedLines = new Set<number>();
  for (const field of after) {
    if (!targeted.has(fieldKey(field.path))) continue;
    for (const line of lines) {
      if (line.kind === "add" && line.afterLine !== null
        && field.startLine <= line.afterLine && line.afterLine <= field.endLine) {
        overwrittenAddedLines.add(line.afterLine);
      }
    }
  }
  markRemovedTableSections(lines, after, targeted, targetsAt, overwrittenAddedLines);

  const hints = new Map<DiffLine, PriorityHint>();
  let startLine: DiffLine | undefined;
  let group: PriorityTarget[] = [];
  const saveGroup = () => {
    if (startLine && group.length) hints.set(startLine, new PriorityHint(group, actions.useCurrent, t));
    startLine = undefined;
    group = [];
  };
  for (const line of lines) {
    if (line.kind === "equal") {
      saveGroup();
      continue;
    }
    const targets = targetsAt.get(line);
    if (!targets?.length) continue;
    startLine ??= line;
    group.push(...targets);
  }
  saveGroup();
  return { hints, overwrittenAddedLines };
}

export class PriorityHint extends WidgetType {
  constructor(
    readonly targets: readonly PriorityTarget[],
    readonly useCurrent: LineActions["useCurrent"],
    readonly t: Translator,
  ) { super(); }

  toDOM(view: EditorView) {
    const row = document.createElement("div");
    row.className = "cm-priority-hint";
    row.contentEditable = "false";
    const paths = this.targets.map(({ path }) => path);
    const labels = paths.map(fieldLabel);
    const deletedCount = this.targets.filter(({ deleted }) => deleted).length;
    const titleKey = deletedCount === this.targets.length
      ? "使用当前配置，保留删除：{path}"
      : deletedCount > 0 ? "使用当前配置并保留各字段现状：{path}" : "使用当前配置：{path}";
    const button = document.createElement("button");
    button.type = "button";
    button.className = "cm-priority-use";
    button.textContent = this.t("使用");
    button.title = this.t(titleKey, { path: labels.join(", ") });
    button.setAttribute("aria-label", button.title);
    // 鼠标操作保留选区，键盘操作后将焦点还给编辑器，避免提示消失时丢失焦点。
    button.addEventListener("mousedown", (event) => event.preventDefault());
    button.addEventListener("click", (event) => {
      event.stopPropagation();
      if (!view.dom.contains(button) || view.state.readOnly) return;
      view.focus();
      this.useCurrent(paths);
    });
    row.append(button);
    for (const { path, showPath } of this.targets) {
      if (showPath) {
        const label = fieldLabel(path);
        const name = document.createElement("code");
        name.textContent = label;
        name.title = label;
        row.append(name);
      }
    }
    return row;
  }
}
