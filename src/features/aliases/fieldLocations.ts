import { jsonLanguage } from "@codemirror/lang-json";
import { Text } from "@codemirror/state";
import type { FieldLocation, FieldLocations } from "../../types";
import type { FieldPath } from "./fieldPriority";

// 仅处理后端已经严格校验的 JSON。键使用语法树位置并解码转义，数组作为一个值。
function jsonFields(content: string): FieldLocation[] {
  if (!content.trim()) return [];
  const text = content.replace(/\r\n/g, "\n");
  const doc = Text.of(text.split("\n"));
  const tree = jsonLanguage.parser.parse(text);
  const fields: FieldLocation[] = [];

  function visit(object: typeof tree.topNode, parent: FieldPath) {
    for (const property of object.getChildren("Property")) {
      const key = property.getChild("PropertyName");
      const value = property.lastChild;
      if (!key || !value || value.type.isError) throw new Error("无法定位 JSON 字段。");
      const path = [...parent, JSON.parse(text.slice(key.from, key.to)) as string];
      if (value.name === "Object") {
        visit(value, path);
      } else {
        const line = doc.lineAt(key.from);
        fields.push({ path, startLine: line.number, startColumn: key.from - line.from,
          endLine: doc.lineAt(value.to - 1).number, array: value.name === "Array" });
      }
    }
  }

  const root = tree.topNode.getChild("Object");
  if (!root) throw new Error("无法定位 JSON 对象。");
  visit(root, []);
  return fields;
}

export function jsonLocations(content: string, template: string, after: string): FieldLocations {
  const current = jsonFields(content);
  return { current, template: jsonFields(template), after: after === content ? current : jsonFields(after) };
}

// 同一行可含多条键值对。多行值通过范围定位，避免为大数组每行分配一份路径。
export function indexLines(fields: readonly FieldLocation[]) {
  const sorted = [...fields].sort((left, right) => left.startLine - right.startLine);
  return (line: number, column?: number) => {
    let low = 0;
    let high = sorted.length;
    while (low < high) {
      const middle = Math.floor((low + high) / 2);
      if (sorted[middle].endLine < line) low = middle + 1;
      else high = middle;
    }
    const paths: FieldPath[] = [];
    for (let i = low; i < sorted.length && sorted[i].startLine <= line; i += 1) {
      const field = sorted[i];
      if (column !== undefined && paths.length && field.startLine === line && field.startColumn > column) break;
      paths.push(field.path);
    }
    return paths;
  };
}
