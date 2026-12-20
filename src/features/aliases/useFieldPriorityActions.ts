import { useLayoutEffect, useMemo, useRef } from "react";
import type { EditorView } from "@codemirror/view";
import type { FieldLocations, MergePriority } from "../../types";
import { setFieldPriority, type FieldPath, type Rules } from "./fieldPriority";
import type { LineActions } from "../preview/priorityHint";

interface Props {
  locations: FieldLocations | null;
  overwrittenPaths: readonly FieldPath[];
  rules: Rules;
  activeRules?: Rules;
  fallback: MergePriority;
  disabled: boolean;
  onChange: (rules: Rules) => void;
}

// 保留差异行快捷设置，并在字段值恢复一致后同步清理失效规则。
export function useFieldPriorityActions({ locations, overwrittenPaths, rules, activeRules, fallback, disabled, onChange }: Props) {
  const editor = useRef<EditorView | null>(null);
  useLayoutEffect(() => {
    if (activeRules && activeRules.length < rules.length) onChange(activeRules);
  }, [activeRules, rules, onChange]);

  const lineActions = useMemo<LineActions | undefined>(() => {
    if (disabled || fallback !== "template" || !locations || !overwrittenPaths.length) return;
    return {
      locations, overwrittenPaths,
      // 同一连续差异区段只触发一次变更，并一次应用该区段中所有字段的优先级。
      useCurrent: (paths) => onChange(paths.reduce((next, path) => setFieldPriority(next, path, "current"), rules)),
    };
  }, [disabled, fallback, locations, overwrittenPaths, rules, onChange]);

  return { editor, lineActions };
}
