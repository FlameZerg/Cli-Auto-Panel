import { useEffect, useMemo, useState } from "react";
import { api } from "../../api";
import type { Kind, MergePreview, MergePriority, PriorityOverride } from "../../types";
import { jsonLocations } from "../aliases/fieldLocations";

interface Input {
  kind: Kind;
  content: string;
  originalContent: string | null;
  template: string | null;
  templateId: string | null;
  mergePriority: MergePriority;
  priorityOverrides: readonly PriorityOverride[];
  configId?: string;
  revision: number;
}

interface Result {
  input: Omit<Input, "priorityOverrides">;
  rules: readonly PriorityOverride[];
  preview: MergePreview | null;
  error: string;
}

// 不可变的草稿、规则和版本共同标识一次预览，任一输入改变立即淘汰旧定位。
export function useMergePreview(input: Input) {
  const { kind, content, template, templateId, mergePriority, priorityOverrides, configId, revision } = input;
  // 只有可能覆盖草稿时才发送原文，切换优先级或撤销编辑立即移除上一轮提示。
  const originalContent = mergePriority === "template" && input.originalContent !== content
    ? input.originalContent : null;
  const request = useMemo(() => ({
    kind, content, originalContent, template, templateId, mergePriority, configId, revision,
  }), [kind, content, originalContent, template, templateId, mergePriority, configId, revision]);
  const [result, setResult] = useState<Result | null>(null);
  // 回写的规则已参与这次合并，可直接沿用结果，避免重复请求和差异闪烁。
  const current = result?.input === request && (result.rules === priorityOverrides
    || result.preview?.priorityOverrides === priorityOverrides) ? result : null;
  useEffect(() => {
    if (template === null || current) return;
    let live = true;
    // 连续输入防抖，只有严格校验成功的当前正文才允许按行操作。
    const timer = window.setTimeout(() => {
      api.previewMerge(kind, content, template, mergePriority, configId ?? null, templateId, priorityOverrides, originalContent)
        .then(({ after, locations, overwrittenPaths, priorityOverrides: activeRules }) => {
          if (!live) return;
          const index = kind === "claude" ? jsonLocations(content, template, after) : locations;
          if (!index) throw new Error("无法读取配置字段位置。");
          setResult({ input: request, rules: priorityOverrides,
            preview: { after, locations: index, overwrittenPaths, priorityOverrides: activeRules }, error: "" });
        })
        .catch((failure) => {
          if (live) setResult({ input: request, rules: priorityOverrides, preview: null, error: String(failure) });
        });
    }, 150);
    return () => { live = false; window.clearTimeout(timer); };
  }, [request, priorityOverrides, current]);
  return {
    // 原文件若无法解析，以修复后第一份通过校验的草稿为后续编辑的比较起点。
    originalContent: input.originalContent ?? (current?.preview ? content : null),
    after: current?.preview?.after ?? null,
    locations: current?.preview?.locations ?? null,
    activeRules: current?.preview?.priorityOverrides,
    overwrittenPaths: current?.preview?.overwrittenPaths ?? [],
    error: current?.error ?? "",
    loading: template !== null && !current,
  };
}
