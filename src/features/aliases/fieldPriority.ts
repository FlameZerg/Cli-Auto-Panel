import type { BindingDraft, MergePriority, PriorityOverride } from "../../types";

export type FieldPath = readonly string[];
export type Rules = readonly PriorityOverride[];
export const noRules: Rules = [];

// 切换时只缓存离开的绑定，重新选择同一模板时取回文件策略和显式来源。
export function switchTemplate(draft: BindingDraft, templateId: string | null): BindingDraft {
  const { mergePriority, priorityOverrides } = draft;
  const prioritiesByTemplate = new Map(draft.prioritiesByTemplate);
  if (draft.templateId) prioritiesByTemplate.set(draft.templateId, { mergePriority, priorityOverrides });
  const next = templateId && prioritiesByTemplate.get(templateId);
  return {
    templateId, prioritiesByTemplate,
    mergePriority: next ? next.mergePriority : templateId ? "template" : mergePriority,
    priorityOverrides: next ? next.priorityOverrides : noRules,
  };
}

// 编码完整键段，区分字面量点号、引号、空键和嵌套路径。
export function fieldKey(path: FieldPath) {
  return JSON.stringify(path);
}

export function fieldLabel(path: FieldPath) {
  return path.map((key) => /^[\w-]+$/u.test(key) ? key : JSON.stringify(key)).join(".");
}

export function setFieldPriority(rules: Rules, path: FieldPath, priority: MergePriority | null): Rules {
  const key = fieldKey(path);
  const others = rules.filter((rule) => fieldKey(rule.path) !== key);
  return priority ? [...others, { path, priority }] : others;
}

export function sameFieldPriorities(left: Rules, right: Rules): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  const sources = new Map(left.map((rule) => [fieldKey(rule.path), rule.priority]));
  return right.every((rule) => sources.get(fieldKey(rule.path)) === rule.priority);
}
