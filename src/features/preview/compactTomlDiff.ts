import type { FieldLocation, FieldLocations } from "../../types";
import { buildLineDiff, type DiffLine } from "./lineDiff";

export interface CompactAddedBlock {
  heading: DiffLine;
  beforeLine: number;
}

const headingPattern = /^\s*\[(?!\[).+\]\s*(?:#.*)?$/u;

// 只识别字段范围之外的普通节标题，排除数组、表数组和多行字符串内的相似文本。
function isHeading(line: DiffLine, fields: readonly FieldLocation[], number: number | null) {
  return number !== null && headingPattern.test(line.text)
    && !fields.some((field) => field.startLine <= number && number <= field.endLine);
}

// 表数组也终止上一节正文，避免将另一节的真实新增内容一起压缩。
function isSectionBoundary(line: DiffLine, fields: readonly FieldLocation[], number: number | null) {
  return isHeading(line, fields, number) || /^\s*\[\[.+\]\]\s*(?:#.*)?$/u.test(line.text)
    && fields.some((field) => field.array && field.startLine === number);
}

function trimBlankLines(lines: readonly DiffLine[]) {
  let start = 0;
  let end = lines.length;
  while (start < end && !lines[start].text.trim()) start += 1;
  while (end > start && !lines[end - 1].text.trim()) end -= 1;
  return lines.slice(start, end);
}

// 仅压缩完整重复的补回节；真实合并及保存预览继续使用未经投影的差异。
export function compactTomlDiff(original: string, current: string, lines: readonly DiffLine[], locations: FieldLocations) {
  const compact = new Map<DiffLine, CompactAddedBlock>();
  if (original === current || !lines.some((line) => line.kind === "add" && isHeading(line, locations.after, line.afterLine))) return compact;
  const edits = buildLineDiff(original, current);
  const deleted = new Map<string, readonly DiffLine[]>();
  for (let index = 0; index < edits.length; index += 1) {
    const heading = edits[index];
    if (heading.kind !== "remove" || !headingPattern.test(heading.text)) continue;
    let start = index + 1;
    // 删除标题文本可能留下空行；这些空行不改变仍保留正文的判定。
    while (start < edits.length && edits[start].kind !== "equal" && !edits[start].text.trim()) start += 1;
    let end = start;
    while (end < edits.length && edits[end].kind === "equal"
      && !isSectionBoundary(edits[end], locations.current, edits[end].afterLine)) end += 1;
    // 正文中的其他编辑必须完整显示，只有到达下一节或文末才允许压缩。
    if (end < edits.length && edits[end].kind !== "equal"
      && !headingPattern.test(edits[end].text)) continue;
    const body = trimBlankLines(edits.slice(start, end));
    const number = body[0]?.afterLine;
    if (!number || locations.current.some((field) => field.startLine < number && number <= field.endLine)) continue;
    const key = heading.text.trim();
    // 相同文本无法唯一定位时保留完整差异，避免把提示放到另一段正文之前。
    if (deleted.has(key)) deleted.set(key, []);
    else deleted.set(key, body);
  }

  for (let index = 0; index < lines.length;) {
    if (lines[index].kind !== "add") { index += 1; continue; }
    const start = index;
    while (index < lines.length && lines[index].kind === "add") index += 1;
    // 与删除行相连的替换区段仍完整展示，避免拆散同一次优先级操作。
    if (lines[start - 1]?.kind === "remove" || lines[index]?.kind === "remove") continue;
    const added = trimBlankLines(lines.slice(start, index));
    const heading = added[0];
    if (!heading || !isHeading(heading, locations.after, heading.afterLine)) continue;
    const body = deleted.get(heading.text.trim());
    const repeated = trimBlankLines(added.slice(1));
    if (repeated.some((line) => isSectionBoundary(line, locations.after, line.afterLine))) continue;
    if (!body?.length || body.length !== repeated.length
      || !body.every((line, offset) => line.text === repeated[offset].text && line.noNewline === repeated[offset].noNewline)) continue;
    const beforeLine = body[0].afterLine;
    if (beforeLine !== null) compact.set(lines[start], { heading, beforeLine });
  }
  return compact;
}
