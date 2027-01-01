use crate::model::{ApplyPlan, Kind, MergePriority, PriorityChange, PriorityOverride, Result};

// 使用键路径而非点分字符串，避免含点的 JSON/TOML 键被误判为嵌套字段。
pub type Overrides = Vec<Vec<String>>;

// 保持当前配置中已有键的相对顺序，仅将重新引入的键插到源配置的邻近位置。
pub(crate) fn stable_key_order(current: &[String], source: &[String], merged: &[String]) -> Vec<String> {
    let merged_keys: std::collections::HashSet<_> = merged.iter().map(String::as_str).collect();
    let current_keys: std::collections::HashSet<_> = current.iter().map(String::as_str).collect();
    let source_positions: std::collections::HashMap<_, _> = source.iter().enumerate()
        .map(|(index, key)| (key.as_str(), index)).collect();
    let mut order: Vec<_> = current.iter().filter(|key| merged_keys.contains(key.as_str())).cloned().collect();
    let new_keys: Vec<_> = source.iter().filter(|key| merged_keys.contains(key.as_str())
        && !current_keys.contains(key.as_str())).cloned()
        .chain(merged.iter().filter(|key| !source_positions.contains_key(key.as_str())
            && !current_keys.contains(key.as_str())).cloned()).collect();

    for key in new_keys {
        let Some(position) = source_positions.get(key.as_str()).copied() else {
            order.push(key);
            continue;
        };
        let next = order.iter().position(|existing| source_positions.get(existing.as_str())
            .is_some_and(|existing_position| *existing_position > position));
        let previous = order.iter().rposition(|existing| source_positions.get(existing.as_str())
            .is_some_and(|existing_position| *existing_position < position));
        let insert_at = next.or_else(|| previous.map(|index| index + 1)).unwrap_or(order.len());
        order.insert(insert_at, key);
    }
    order
}

#[cfg(test)]
pub(crate) fn rule(path: &[&str], priority: MergePriority) -> PriorityOverride {
    PriorityOverride { path: path.iter().map(|key| key.to_string()).collect(), priority }
}

pub fn protected(overrides: &[Vec<String>], path: &[String]) -> bool {
    overrides.iter().any(|entry| path.starts_with(entry))
}

pub fn has_protected_children(overrides: &[Vec<String>], path: &[String]) -> bool {
    overrides.iter().any(|entry| entry.starts_with(path))
}

pub fn preserve(overrides: &mut Overrides, path: &[String]) {
    if !protected(overrides, path) {
        overrides.retain(|entry| !entry.starts_with(path));
        overrides.push(path.to_vec());
    }
}

// 两种格式共用路径遍历，预览和规则清理沿用实际合并的值比较方式。
pub(crate) trait FieldValue: Sized {
    fn fields(&self) -> Option<impl Iterator<Item = (&str, &Self)>>;
    fn child(&self, key: &str) -> Option<&Self>;
    fn same(&self, other: &Self) -> bool;

    fn at_path(&self, path: &[String]) -> Option<&Self> {
        path.iter().try_fold(self, |value, key| value.child(key))
    }
}

// 比较合并前的两份原文。当前值回到通用值后，后续同步应重新跟随文件策略。
pub fn active_rules<T: FieldValue>(
    kind: Kind, rules: &[PriorityOverride], current: &T, template: &T,
) -> Result<Vec<PriorityOverride>> {
    let mut active = normalize_rules(kind, rules)?;
    active.retain(|rule| {
        if rule.priority == MergePriority::Template { return true; }
        let local = current.at_path(&rule.path);
        let shared = template.at_path(&rule.path);
        // 缺失可能是有意保留的删除。对象或表仍需走原有结构冲突校验。
        !matches!((local, shared), (Some(a), Some(b)) if a.fields().is_none() && a.same(b))
    });
    Ok(active)
}

// 排序后只需检查相邻路径。空字符串可以是合法键，空路径则会指向整份文件。
pub(crate) fn normalize_rules(kind: Kind, rules: &[PriorityOverride]) -> Result<Vec<PriorityOverride>> {
    // 根表深度为零，最末一级表内仍允许包含一个叶子键。
    let limit = match kind { Kind::Codex => 65, Kind::Claude => 127 };
    if rules.iter().any(|rule| rule.path.is_empty() || rule.path.len() > limit) {
        return Err(format!("字段优先级路径必须包含 1 至 {limit} 个键段。"));
    }
    let mut normalized = rules.to_vec();
    normalized.sort_by(|left, right| left.path.cmp(&right.path));
    for pair in normalized.windows(2) {
        if pair[1].path.starts_with(&pair[0].path) {
            return Err(format!("字段优先级路径重复或存在父子冲突：{:?}", pair[1].path));
        }
    }
    Ok(normalized)
}

impl PriorityOverride {
    // 选取本轮合并前的来源，缺失本身也是用户选择的结果。
    pub fn source<T>(&self, current: T, template: T) -> T {
        match self.priority {
            MergePriority::Current => current,
            MergePriority::Template => template,
        }
    }

    pub fn conflict(&self) -> String {
        format!("字段 {:?} 的结构已变化，无法应用字段优先级。请检查父级或数组。", self.path)
    }
}

// 以重命名后的文件身份比较两个快照，新增、解绑和恢复也展示对应的规则变化。
pub fn priority_changes(plan: &ApplyPlan) -> Vec<PriorityChange> {
    use std::collections::BTreeMap;
    let mut changes = BTreeMap::new();
    let renames: BTreeMap<_, _> = plan.identity_changes.iter()
        .filter_map(|change| Some((change.before.as_ref()?, change.after.as_ref()?))).collect();
    for (after, state) in [(false, &plan.before_state), (true, &plan.after_state)] {
        for binding in state.bindings.iter().filter(|binding| !binding.priority_overrides.is_empty()) {
            let id = if after { &binding.config_id } else {
                renames.get(&binding.config_id).copied().unwrap_or(&binding.config_id)
            };
            let file = binding.config_path.as_ref().unwrap_or(id);
            for rule in &binding.priority_overrides {
                let change = changes.entry((id, &rule.path)).or_insert_with(|| PriorityChange {
                    file: file.clone(), path: rule.path.clone(), before: None, after: None,
                });
                if after {
                    change.file = file.clone();
                    change.after = Some(rule.priority);
                } else {
                    change.before = Some(rule.priority);
                }
            }
        }
    }
    changes.into_values().filter(|change| change.before != change.after).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use MergePriority::{Current, Template};

    #[test]
    fn validate_paths_and_legacy_bindings() {
        let empty_key = rule(&[""], Current);
        let child = rule(&["a", "b"], Template);
        let normalized = normalize_rules(Kind::Codex, &[child.clone(), empty_key.clone()]).unwrap();
        assert_eq!(normalized, [empty_key, child.clone()]);
        for kind in [Kind::Claude, Kind::Codex] {
            for invalid in [
                vec![rule(&[], Current)], vec![rule(&["a"; 128], Current)],
                vec![child.clone(), child.clone()], vec![child.clone(), rule(&["a"], Current)],
            ] {
                assert!(normalize_rules(kind, &invalid).is_err());
            }
        }
        assert!(normalize_rules(Kind::Codex, &[rule(&["a"; 66], Current)]).is_err());
        assert!(serde_json::from_str::<PriorityOverride>(r#"{"path":["a"],"priority":"follow"}"#).is_err());
        // 旧快照读取后仍省略空规则，避免只读回写破坏历史比较。
        let old = serde_json::json!({"templateId":"t","configId":"c","appliedContent":"{}",
            "appliedRevision":1,"lastHash":"h"});
        let binding: crate::model::Binding = serde_json::from_value(old.clone()).unwrap();
        assert!(binding.priority_overrides.is_empty());
        assert_eq!(serde_json::to_value(binding).unwrap(), old);
    }

    #[test]
    fn stable_key_order_preserves_current_order_and_restores_missing_neighbors() {
        let current = strings(&["first", "last"]);
        let source = strings(&["last", "removed", "first"]);
        let merged = strings(&["first", "last", "removed"]);
        assert_eq!(stable_key_order(&current, &source, &merged), strings(&["removed", "first", "last"]));

        let current = strings(&["type", "startup", "required"]);
        let source = strings(&["type", "startup", "tool", "approval", "required"]);
        let merged = strings(&["type", "startup", "required", "tool", "approval"]);
        assert_eq!(stable_key_order(&current, &source, &merged),
            strings(&["type", "startup", "tool", "approval", "required"]));
    }

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }
}
