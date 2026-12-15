import { useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { EditorView } from "@codemirror/view";
import { Modal } from "../../components/Modal";
import { useI18n } from "../../theme";
import type { FieldLocations, MergePriority } from "../../types";
import { fieldKey, fieldLabel, noRules, setFieldPriority, type FieldPath, type Rules } from "./fieldPriority";
import { indexLines } from "./fieldLocations";
import type { LineActions } from "../preview/priorityHint";

interface Props {
  locations: FieldLocations | null;
  rules: Rules;
  fallback: MergePriority;
  disabled: boolean;
  onChange: (rules: Rules) => void;
}

interface Selection {
  paths: FieldPath[];
  index: number;
}

// 快捷操作直接保留所点的键；完整管理面板仅从文件优先级菜单主动打开。
export function useFieldPriority({ locations, overwrittenPaths, rules, activeRules, fallback, disabled, onChange }:
  Props & { overwrittenPaths: readonly FieldPath[]; activeRules?: Rules }) {
  const editor = useRef<EditorView | null>(null);
  const [selection, setSelection] = useState<Selection | null>(null);
  // 预览只会移除已恢复的规则。在下一次输入前回写草稿，避免再次编辑时复活旧选择。
  useLayoutEffect(() => {
    if (activeRules && activeRules.length < rules.length) onChange(activeRules);
  }, [activeRules, rules, onChange]);

  const lineActions = useMemo<LineActions | undefined>(() => {
    if (disabled || fallback !== "template" || !locations || !overwrittenPaths.length) return;
    return {
      locations, overwrittenPaths,
      useCurrent: (path) => onChange(setFieldPriority(rules, path, "current")),
    };
  }, [disabled, fallback, locations, overwrittenPaths, rules, onChange]);

  function openAll() {
    const state = editor.current?.state;
    const line = state?.doc.lineAt(state.selection.main.head);
    const cursorPath = state && line && locations
      ? indexLines(locations.current)(line.number, state.selection.main.head - line.from).at(-1) : null;
    // 已指定的路径置顶，即使两侧都缺失或结构已冲突，仍能恢复跟随。
    const fields = new Map(rules.map((rule) => [fieldKey(rule.path), rule.path]));
    for (const field of [...locations?.current ?? [], ...locations?.template ?? []]) {
      fields.set(fieldKey(field.path), field.path);
    }
    const paths = Array.from(fields.values());
    const index = cursorPath ? paths.findIndex((path) => fieldKey(path) === fieldKey(cursorPath)) : 0;
    if (paths.length) setSelection({ paths, index: Math.max(0, index) });
  }

  const control = selection && <FieldPriorityControl selection={selection} locations={locations} rules={rules}
    fallback={fallback} disabled={disabled} onChange={onChange}
    onSelect={(index) => setSelection({ ...selection, index })}
    onClose={() => setSelection(null)} />;
  const canManage = !disabled && (rules.length || locations?.current.length || locations?.template.length);
  return { editor, control, open: canManage ? openAll : undefined, lineActions };
}

function FieldPriorityControl({ selection, rules, locations, fallback, disabled, onChange, onSelect, onClose }:
  Props & { selection: Selection; onSelect: (index: number) => void; onClose: () => void }) {
  const { t } = useI18n();
  const group = useId();
  const { paths, index } = selection;
  const path = paths[index];
  const key = fieldKey(path);
  const assigned = new Map(rules.map((rule) => [fieldKey(rule.path), rule.priority]));
  const choice = assigned.get(key) ?? null;
  const current = locations?.current.find((field) => fieldKey(field.path) === key);
  const template = locations?.template.find((field) => fieldKey(field.path) === key);
  const fallbackLabel = t(fallback === "current" ? "当前配置优先" : "通用配置优先");
  const options = [
    { value: null, label: t("跟随文件优先级（{priority}）", { priority: fallbackLabel }), missing: false },
    { value: "current", label: t("使用当前配置"), missing: !current },
    { value: "template", label: t("使用通用配置"), missing: !template },
  ] as const;

  return <Modal title={t("行优先级")} onClose={onClose} footer={<>
    <button type="button" disabled={disabled || !rules.length}
      onClick={() => onChange(noRules)}>{t("全部恢复跟随")}</button>
    <button type="button" className="primary" onClick={onClose}>{t("完成")}</button>
  </>}>
    {paths.length > 1 && <label>{t("配置字段")}
      <select ref={(node) => node?.setAttribute("autofocus", "")}
        value={index} onChange={(event) => onSelect(Number(event.target.value))}>
        {paths.map((item, i) => {
          const source = assigned.get(fieldKey(item));
          const label = source ? t(source === "current" ? "当前" : "通用") : "";
          return <option key={fieldKey(item)} value={i}>{fieldLabel(item)}{label && ` · ${label}`}</option>;
        })}
      </select>
    </label>}
    <fieldset className="field-priority-options">
      <legend>{fieldLabel(path)}</legend>
      {current?.array || template?.array ? <p className="muted">{t("选择作用于整个数组。")}</p>
        : [current, template].some((field) => field && field.endLine > field.startLine)
          && <p className="muted">{t("选择作用于整个多行值。")}</p>}
      {options.map(({ value, label, missing }) => <label key={value ?? "follow"} className="check">
        <input type="radio" name={group} value={value ?? "follow"} checked={choice === value}
          ref={(node) => node?.toggleAttribute("autofocus", paths.length === 1 && choice === value)}
          disabled={disabled || (value !== null && !locations)}
          onChange={() => onChange(setFieldPriority(rules, path, value))} />
        <span>{label}{locations && missing && <small>{current
          ? t("此来源缺少该字段，将移除该字段。") : t("此来源缺少该字段，将保持缺失。")}</small>}</span>
      </label>)}
    </fieldset>
  </Modal>;
}
