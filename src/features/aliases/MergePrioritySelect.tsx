import type { MergePriority } from "../../types";
import { useI18n } from "../../theme";

interface Props {
  value: MergePriority;
  disabled: boolean;
  onChange: (value: MergePriority) => void;
  onManage?: () => void;
  ruleCount: number;
}

// 保留原有短标签；合并选择不改变已保存的绑定关系。
export function MergePrioritySelect({ value, disabled, onChange, onManage, ruleCount }: Props) {
  const { t } = useI18n();
  const description = t(value === "current"
    ? "同名字段优先使用当前配置。"
    : "同名字段优先使用通用配置。");
  return <select aria-label={t("合并优先级")} title={description} value={value} disabled={disabled}
    onChange={(event) => {
      const next = event.currentTarget.value;
      // 管理规则只在展开菜单时出现，关闭后仍显示所选的文件策略。
      if (next === "fields") onManage?.();
      else if (next === "current" || next === "template") onChange(next);
    }}>
    <option value="current">{t("当前配置优先")}</option>
    <option value="template">{t("通用配置优先")}</option>
    {onManage && <option value="fields">{t("行优先级（{count}）", { count: ruleCount })}</option>}
  </select>;
}
