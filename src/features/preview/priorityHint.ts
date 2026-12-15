import { EditorView, WidgetType } from "@codemirror/view";
import type { Translator } from "../../locales";
import type { FieldLocations } from "../../types";
import { indexLines } from "../aliases/fieldLocations";
import { fieldKey, fieldLabel, type FieldPath } from "../aliases/fieldPriority";
import type { DiffLine } from "./lineDiff";

export interface LineActions {
  locations: FieldLocations;
  overwrittenPaths: readonly FieldPath[];
  useCurrent: (path: FieldPath) => void;
}

// 一条规则对应一个语义值。多行值只标第一次差异，同一行的多个冲突共享一行操作区。
export function priorityHints(lines: readonly DiffLine[], actions: LineActions, t: Translator) {
  const { current, after } = actions.locations;
  const pending = new Set(actions.overwrittenPaths.map(fieldKey));
  const present = new Set(current.map((field) => fieldKey(field.path)));
  const hints = new Map<DiffLine, PriorityHint>();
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
        const targets = paths.map((path) => ({ path, deleted: !present.has(fieldKey(path)) }));
        hints.set(line, new PriorityHint(targets, fields.length > 1, actions.useCurrent, t));
      }
      if (!pending.size) break;
    }
  }
  return hints;
}

export class PriorityHint extends WidgetType {
  constructor(
    readonly targets: readonly { path: FieldPath; deleted: boolean }[],
    readonly showPath: boolean,
    readonly useCurrent: LineActions["useCurrent"],
    readonly t: Translator,
  ) { super(); }

  toDOM(view: EditorView) {
    const row = document.createElement("div");
    row.className = "cm-priority-hint";
    row.contentEditable = "false";
    for (const { path, deleted } of this.targets) {
      const label = fieldLabel(path);
      const button = document.createElement("button");
      button.type = "button";
      button.className = "cm-priority-use";
      button.textContent = this.t("使用");
      button.title = this.t(deleted ? "使用当前配置，保留删除：{path}" : "使用当前配置：{path}", { path: label });
      button.setAttribute("aria-label", button.title);
      // 鼠标操作保留选区，键盘操作后将焦点还给编辑器，避免提示消失时丢失焦点。
      button.addEventListener("mousedown", (event) => event.preventDefault());
      button.addEventListener("click", (event) => {
        event.stopPropagation();
        if (!view.dom.contains(button) || view.state.readOnly) return;
        view.focus();
        this.useCurrent(path);
      });
      row.append(button);
      if (this.showPath) {
        const name = document.createElement("code");
        name.textContent = label;
        name.title = label;
        row.append(name);
      }
    }
    return row;
  }
}
