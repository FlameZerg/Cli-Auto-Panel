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

interface PriorityTarget {
  path: FieldPath;
  deleted: boolean;
  showPath: boolean;
}

// 一条规则对应一个语义值；整个连续差异区段共享最上方的操作，包括节标题和空行。
export function priorityHints(lines: readonly DiffLine[], actions: LineActions, t: Translator) {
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
    startLine ??= line;
    group.push(...(targetsAt.get(line) ?? []));
  }
  saveGroup();
  return hints;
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
