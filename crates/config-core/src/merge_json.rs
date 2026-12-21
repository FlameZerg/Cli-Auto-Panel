use crate::{merge_policy::{self, FieldValue, Overrides}, model::{Kind, MergePriority, PriorityOverride, Result}};
use crate::preview_fields::{overwritten_paths, PreviewFields};
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Number, Value};
use std::collections::HashSet;
use std::fmt;

struct StrictValue(Value);

// 重复键会使覆盖结果含糊，解析时保留这项格式检查。
impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct JsonVisitor;
        impl<'de> Visitor<'de> for JsonVisitor {
            type Value = StrictValue;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("合法的 JSON 值")
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> std::result::Result<Self::Value, E> {
                Ok(StrictValue(Value::Bool(v)))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Self::Value, E> {
                Ok(StrictValue(Value::Number(v.into())))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Self::Value, E> {
                Ok(StrictValue(Value::Number(v.into())))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Self::Value, E> {
                Number::from_f64(v)
                    .map(|n| StrictValue(Value::Number(n)))
                    .ok_or_else(|| E::custom("不支持非有限数字"))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Self::Value, E> {
                Ok(StrictValue(Value::String(v.to_owned())))
            }
            fn visit_string<E: de::Error>(self, v: String) -> std::result::Result<Self::Value, E> {
                Ok(StrictValue(Value::String(v)))
            }
            fn visit_unit<E: de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(StrictValue(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> std::result::Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                while let Some(v) = a.next_element::<StrictValue>()? {
                    values.push(v.0);
                }
                Ok(StrictValue(Value::Array(values)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> std::result::Result<Self::Value, A::Error> {
                let mut values = Map::new();
                while let Some(key) = a.next_key::<String>()? {
                    if values.contains_key(&key) {
                        return Err(de::Error::custom(format!("配置包含重复键：{key}")));
                    }
                    values.insert(key, a.next_value::<StrictValue>()?.0);
                }
                Ok(StrictValue(Value::Object(values)))
            }
        }
        deserializer.deserialize_any(JsonVisitor)
    }
}

pub fn parse(text: &str) -> Result<Value> {
    let mut deserializer = serde_json::Deserializer::from_str(text);
    let result = StrictValue::deserialize(&mut deserializer)
        .and_then(|value| deserializer.end().map(|_| value.0))
        .map_err(|error| format!("JSON 解析失败：{error}"))?;
    if !result.is_object() {
        return Err("Claude 配置与通用配置必须是 JSON 对象。".into());
    }
    Ok(result)
}

pub fn render(value: &Value) -> Result<String> {
    serde_json::to_string_pretty(value)
        .map(|s| format!("{s}\n"))
        .map_err(|_| "JSON 序列化失败。".into())
}

fn merge_object(
    current: &Map<String, Value>, previous: &Map<String, Value>, selected: &Map<String, Value>,
    parent: &[String], overrides: &mut Overrides, priority: MergePriority,
) -> Map<String, Value> {
    let mut result = current.clone();
    let current_keys: Vec<_> = current.keys().cloned().collect();
    // 保留输入配置的键顺序；仅对重复键去重，避免新建草稿被字典序重排。
    let mut seen = HashSet::new();
    let keys: Vec<String> = previous.keys().chain(selected.keys())
        .filter_map(|key| {
            let key = key.to_owned();
            seen.insert(key.clone()).then_some(key)
        }).collect();
    for key in &keys {
        let key = key.to_owned();
        let path: Vec<_> = parent.iter().cloned().chain(std::iter::once(key.clone())).collect();
        if priority == MergePriority::Current && merge_policy::protected(overrides, &path) { continue; }
        let value = merge_value(current.get(&key), previous.get(&key), selected.get(&key), &path, overrides, priority);
        match value {
            Some(value) => { result.insert(key.clone(), value); }
            None => { result.shift_remove(&key); }
        }
    }
    // 与 TOML 保持一致，保留已有键顺序，只调整重新引入字段的插入位置。
    let merged_keys: Vec<_> = result.keys().cloned().collect();
    let ordered_keys = merge_policy::stable_key_order(&current_keys, &keys, &merged_keys);
    let mut ordered = Map::new();
    for key in ordered_keys {
        if let Some(value) = result.remove(&key) { ordered.insert(key, value); }
    }
    ordered
}

fn merge_value(
    current: Option<&Value>, previous: Option<&Value>, selected: Option<&Value>,
    path: &[String], overrides: &mut Overrides, priority: MergePriority,
) -> Option<Value> {
    // 对象逐键同步；数组视为完整用户值，绝不按子集删除数组中的对象。
    if let Some(current_object) = current.and_then(Value::as_object) {
        if (previous.map_or(true, Value::is_object) || (priority == MergePriority::Template && selected.is_some()))
            && selected.map_or(true, Value::is_object) {
            let empty = Map::new();
            let object = merge_object(current_object,
                previous.and_then(Value::as_object).unwrap_or(&empty),
                selected.and_then(Value::as_object).unwrap_or(&empty), path, overrides, priority);
            // 当前优先保留已有空对象，只有通用优先才同步移除已删除的空公共对象。
            return if object.is_empty() && selected.is_none() && priority == MergePriority::Template {
                None
            } else { Some(Value::Object(object)) };
        }
    }
    // 公共字段跟随新版，旧公共字段被删除时同步删除；对象已逐键处理，别名独有子键保持原样。
    if priority == MergePriority::Template && (selected.is_some() || previous.is_some()) {
        return selected.cloned();
    }
    if merge_policy::has_protected_children(overrides, path) {
        merge_policy::preserve(overrides, path);
        return current.cloned();
    }
    if current == previous {
        // 已有同名值始终服从当前优先；两份基线都没有该字段时，才补入通用的新字段。
        return current.or(selected).cloned();
    }
    if previous.is_none() && current == selected { return current.cloned(); }
    // 当前优先持续保护手动修改与删除，通用优先分支才重新应用公共值。
    merge_policy::preserve(overrides, path);
    current.cloned()
}

// 仅对象展开为子字段；null、数组和数值沿用严格解析后的语义。
impl FieldValue for Value {
    fn fields(&self) -> Option<impl Iterator<Item = (&str, &Self)>> {
        self.as_object().map(|object| object.iter().map(|(key, value)| (key.as_str(), value)))
    }

    fn child(&self, key: &str) -> Option<&Self> { self.get(key) }
    fn same(&self, other: &Self) -> bool { self == other }
}

pub fn sync(
    config: &str, previous: Option<&str>, snippet: &str, protected: &[Vec<String>],
    priority: MergePriority, priority_overrides: &[PriorityOverride], preview: Option<&mut PreviewFields<'_>>,
) -> Result<(String, Overrides, Vec<PriorityOverride>)> {
    let current = parse(config)?;
    let previous = previous.filter(|text| !text.trim().is_empty()).map(parse).transpose()?
        .unwrap_or_else(|| Value::Object(Map::new()));
    let selected = if snippet.trim().is_empty() { Value::Object(Map::new()) } else { parse(snippet)? };
    let rules = merge_policy::active_rules(Kind::Claude, priority_overrides, &current, &selected)?;
    // 通用优先重新计算保护路径，不保留已被通用值覆盖的旧手动记录。
    let mut overrides = if priority == MergePriority::Current { protected.to_vec() } else { Vec::new() };
    let (Value::Object(current_object), Value::Object(previous_object), Value::Object(selected_object)) =
        (&current, &previous, &selected) else { return Err("配置必须是 JSON 对象。".into()); };
    let mut result = Value::Object(merge_object(
        current_object, previous_object, selected_object, &[], &mut overrides, priority,
    ));
    // 基础合并可能整块替换或跳过对象，显式规则必须在此之后逐路径应用。
    for rule in &rules {
        apply_rule(&mut result, Some(&current), Some(&selected), &rule.path, rule)?;
    }
    if let Some(fields) = preview {
        if let Some(original) = fields.original {
            fields.overwritten_paths = overwritten_paths(&parse(original)?, &current, &result);
        }
    }
    // 无语义变化时保留缩进、换行及末尾空白，避免仅切换绑定就重写文件。
    let output = if result == current { config.to_owned() } else { render(&result)? };
    Ok((output, overrides, rules))
}

fn apply_rule(
    result: &mut Value, current: Option<&Value>, template: Option<&Value>,
    path: &[String], rule: &PriorityOverride,
) -> Result<()> {
    let (key, rest) = path.split_first().ok_or_else(|| rule.conflict())?;
    // 数组只能整项取值，两侧任一父级改变类型都不能推断为字段删除。
    if current.is_some_and(|v| !v.is_object()) || template.is_some_and(|v| !v.is_object()) {
        return Err(rule.conflict());
    }
    let local = current.and_then(|v| v.get(key.as_str()));
    let shared = template.and_then(|v| v.get(key.as_str()));
    let object = result.as_object_mut().ok_or_else(|| rule.conflict())?;
    if rest.is_empty() {
        if local.is_some_and(Value::is_object) || shared.is_some_and(Value::is_object) {
            return Err(rule.conflict());
        }
        match rule.source(local, shared) {
            Some(value) => { object.insert(key.clone(), value.clone()); }
            None => { object.shift_remove(key); }
        }
        return Ok(());
    }
    // 基础合并已删掉的父对象，不能因选择一个缺失的子项而重新出现。
    let keep_empty = local.is_some() && object.contains_key(key);
    let target = object.entry(key.clone()).or_insert_with(|| Value::Object(Map::new()));
    apply_rule(target, local, shared, rest, rule)?;
    // 仅清理合并引入的空壳，保留用户原有的空对象。
    if !keep_empty && target.as_object().is_some_and(Map::is_empty) {
        object.shift_remove(key);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_policy::rule;
    use MergePriority::{Current, Template};
    use serde_json::json;

    #[test]
    fn explicit_sources_survive_default_changes_and_reset() {
        let local = r#"{"model":"local","model_reasoning_effort":"medium","model_verbosity":"low"}"#;
        let shared = r#"{"model":"shared","model_reasoning_effort":"high","model_verbosity":"medium"}"#;
        let rules = [rule(&["model"], Current), rule(&["model_reasoning_effort"], Template)];
        for priority in [Template, Current, Template] {
            let output = sync(local, None, shared, &[], priority, &rules, None).unwrap().0;
            let value = parse(&output).unwrap();
            assert_eq!(value["model"], "local");
            assert_eq!(value["model_reasoning_effort"], "high");
            assert_eq!(value["model_verbosity"], if priority == Current { "low" } else { "medium" });
            let reset = sync(local, None, shared, &[], priority, &[], None).unwrap().0;
            assert_eq!(parse(&reset).unwrap(), parse(if priority == Current { local } else { shared }).unwrap());
        }
        let original = "{\r\n  \"model\": \"local\"\r\n}\r\n";
        assert_eq!(sync(original, None, original, &[], Template, &rules, None).unwrap().0, original);
    }

    #[test]
    fn nested_rules_override_only_the_selected_leaf() {
        let local = r#"{"a":{"b":1,"c":0},"a.b":3,"b":4,"arr":[1],"nil":true}"#;
        let shared = r#"{"a":{"b":2,"c":2},"a.b":0,"b":5,"arr":[],"nil":null,"empty":""}"#;
        let rules = [rule(&["a","b"], Template), rule(&["a.b"], Current), rule(&["arr"], Template),
            rule(&["nil"], Template), rule(&["empty"], Template)];
        let protected = vec![vec!["a".into()]];
        let output = sync(local, None, shared, &protected, Current, &rules, None).unwrap().0;
        assert_eq!(parse(&output).unwrap(), json!({"a":{"b":2,"c":0},"a.b":3,"b":4,"arr":[],"nil":null,"empty":""}));
        let output = sync("{}", None, shared, &protected, Current, &rules, None).unwrap().0;
        assert_eq!(parse(&output).unwrap()["a"], json!({"b":2}));
        for path in [&["a"][..], &["arr","0"], &["nil","x"]] {
            assert!(sync(local, None, shared, &[], Current, &[rule(path, Template)], None).is_err());
        }
        assert!(sync(r#"{"x":1,"x":2}"#, None, "{}", &[], Current, &rules, None).is_err());
    }

    #[test]
    fn missing_sources_remove_only_the_target_and_resume_when_restored() {
        let shared = r#"{"parent":{"x":true,"y":2}}"#;
        let path = ["parent", "x"];
        let local = [rule(&path, Current)];
        let remote = [rule(&path, Template)];
        let output = sync("{}", None, shared, &[], Template, &local, None).unwrap().0;
        assert_eq!(parse(&output).unwrap(), json!({"parent":{"y":2}}));
        let output = sync(shared, Some(shared), "{}", &[], Template, &local, None).unwrap().0;
        assert_eq!(parse(&output).unwrap(), json!({"parent":{"x":true}}));
        assert_eq!(sync(shared, Some(shared), "{}", &[], Template, &remote, None).unwrap().0, "{}\n");
        let output = sync(shared, Some(shared), "{}", &[], Current, &remote, None).unwrap().0;
        assert_eq!(parse(&output).unwrap(), json!({"parent":{"y":2}}));
        let output = sync(&output, Some(shared), shared, &[], Current, &remote, None).unwrap().0;
        assert_eq!(parse(&output).unwrap(), parse(shared).unwrap());
        let only = r#"{"parent":{"x":1}}"#;
        assert_eq!(sync("{}", None, only, &[], Template, &local, None).unwrap().0, "{}");
    }
}
