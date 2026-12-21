use crate::{merge_policy::{self, FieldValue, Overrides}, model::{FieldLocation, FieldLocations, Kind, MergePriority, PriorityOverride, Result}};
use toml_edit::{DocumentMut, ImDocument, Item, TableLike, Value};
use crate::preview_fields::{overwritten_paths, PreviewFields};
use std::collections::HashSet;

pub fn parse(text: &str) -> Result<DocumentMut> {
    parse_document(text).map(ImDocument::into_mut)
}

fn parse_document(text: &str) -> Result<ImDocument<&str>> {
    let doc = ImDocument::parse(text).map_err(|error| format!("TOML 解析失败：{error}"))?;
    check_table_depth(doc.as_table(), 0)?;
    Ok(doc)
}

fn check_table_depth(table: &dyn TableLike, depth: usize) -> Result<()> {
    if depth > 64 {
        return Err("TOML 嵌套超过 64 层，已停止处理。".into());
    }
    for (_, item) in table.iter() {
        if let Some(child) = item.as_table_like() {
            check_table_depth(child, depth + 1)?;
        }
        if let Some(tables) = item.as_array_of_tables() {
            for child in tables.iter() {
                check_table_depth(child, depth + 1)?;
            }
        }
        if let Some(Value::Array(values)) = item.as_value() {
            for value in values.iter() { check_value_depth(value, depth + 1)?; }
        }
    }
    Ok(())
}

fn check_value_depth(value: &Value, depth: usize) -> Result<()> {
    if depth > 64 { return Err("TOML 值嵌套超过 64 层，已停止处理。".into()); }
    match value {
        Value::InlineTable(table) => check_table_depth(table, depth + 1),
        Value::Array(values) => {
            for value in values.iter() { check_value_depth(value, depth + 1)?; }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn table_equal(target: &dyn TableLike, source: &dyn TableLike) -> bool {
    target.len() == source.len()
        && source.iter().all(|(key, value)| target.get(key).is_some_and(|item| item_equal(item, value)))
}

fn value_equal(target: &Value, source: &Value) -> bool {
    match (target, source) {
        (Value::String(t), Value::String(s)) => t.value() == s.value(),
        (Value::Integer(t), Value::Integer(s)) => t.value() == s.value(),
        (Value::Float(t), Value::Float(s)) => {
            t.value() == s.value() || (t.value().is_nan() && s.value().is_nan())
        }
        (Value::Boolean(t), Value::Boolean(s)) => t.value() == s.value(),
        (Value::Datetime(t), Value::Datetime(s)) => t.value() == s.value(),
        (Value::InlineTable(t), Value::InlineTable(s)) => table_equal(t, s),
        (Value::Array(t), Value::Array(s)) => {
            t.len() == s.len() && t.iter().zip(s.iter()).all(|(t, s)| value_equal(t, s))
        }
        _ => false,
    }
}

fn item_equal(target: &Item, source: &Item) -> bool {
    if let (Some(t), Some(s)) = (target.as_table_like(), source.as_table_like()) {
        return table_equal(t, s);
    }
    if let (Some(t), Some(s)) = (target.as_array_of_tables(), source.as_array_of_tables()) {
        return t.len() == s.len() && t.iter().zip(s.iter()).all(|(t, s)| table_equal(t, s));
    }
    match (target.as_value(), source.as_value()) {
        (Some(t), Some(s)) => value_equal(t, s),
        _ => target.is_none() && source.is_none(),
    }
}

// TableLike::insert 会重排已有键的空白并清除前置注释。
// 更新已有值时沿用目标的键与行尾格式，新增或跨结构转换仍交由 toml_edit 处理。
fn put_item(table: &mut dyn TableLike, key: &str, mut item: Item) {
    if let Some(slot) = table.get_mut(key) {
        if let (Some(old), Some(next)) = (slot.as_value(), item.as_value_mut()) {
            *next.decor_mut() = old.decor().clone();
            *slot = item;
            return;
        }
        if slot.is_table() && item.is_table() || slot.is_array_of_tables() && item.is_array_of_tables() {
            *slot = item;
            return;
        }
    }
    table.insert(key, item);
}

fn reorder_table(target: &mut dyn TableLike, previous: &dyn TableLike, selected: &dyn TableLike,
    current: &[String]) {
    let source: Vec<_> = previous.iter().chain(selected.iter()).map(|(key, _)| key.to_owned())
        .fold((HashSet::new(), Vec::new()), |(mut seen, mut keys), key| {
            if seen.insert(key.clone()) { keys.push(key); }
            (seen, keys)
        }).1;
    let merged: Vec<_> = target.iter().map(|(key, _)| key.to_owned()).collect();
    let keys = merge_policy::stable_key_order(current, &source, &merged);
    if keys == current { return; }

    // 通过 entry_format 保留解析得到的键装饰和注释，再按新顺序重建表项。
    let entries: Vec<_> = keys.into_iter().map(|key| {
        let (formatted, item) = target.get_key_value(&key).expect("表项顺序来自同一张表");
        (formatted.clone(), item.clone())
    }).collect();
    target.clear();
    for (key, item) in entries {
        target.entry_format(&key).or_insert(item);
    }
}

fn merge_table(
    target: &mut dyn TableLike, previous: &dyn TableLike, selected: &dyn TableLike,
    parent: &[String], overrides: &mut Overrides, priority: MergePriority,
) {
    let current_order: Vec<_> = target.iter().map(|(key, _)| key.to_owned()).collect();
    // 保留输入配置的表项顺序；仅对重复键去重，避免新建草稿被字典序重排。
    let mut seen = HashSet::new();
    let keys: Vec<String> = previous.iter().chain(selected.iter())
        .filter_map(|(key, _)| {
            let key = key.to_owned();
            seen.insert(key.clone()).then_some(key)
        }).collect();
    for key in keys {
        let path: Vec<_> = parent.iter().cloned().chain(std::iter::once(key.clone())).collect();
        if priority == MergePriority::Current && merge_policy::protected(overrides, &path) { continue; }
        let result = merge_item(target.get(&key), previous.get(&key), selected.get(&key), &path, overrides, priority);
        match result {
            Some(item) => put_item(target, &key, item),
            None => { target.remove(&key); }
        }
    }
    // 缺失字段由 table.insert 追加到末尾；将其插回旧基线和共享配置中的邻近位置。
    reorder_table(target, previous, selected, &current_order);
}

fn merge_item(
    current: Option<&Item>, previous: Option<&Item>, selected: Option<&Item>,
    path: &[String], overrides: &mut Overrides, priority: MergePriority,
) -> Option<Item> {
    // 只修改克隆后的表；保留原有注释及格式，不改变输入文档。
    if let Some(current) = current.filter(|item| item.as_table_like().is_some()) {
        if (previous.map_or(true, |item| item.as_table_like().is_some())
            || (priority == MergePriority::Template && selected.is_some()))
            && selected.map_or(true, |item| item.as_table_like().is_some()) {
            let mut result = current.clone();
            let empty = toml_edit::Table::new();
            let table = result.as_table_like_mut()?;
            merge_table(table, previous.and_then(Item::as_table_like).unwrap_or(&empty),
                selected.and_then(Item::as_table_like).unwrap_or(&empty), path, overrides, priority);
            // 当前优先保留已有空表，通用优先才同步移除已删除的空公共表。
            return if table.is_empty() && selected.is_none() && priority == MergePriority::Template {
                None
            } else { Some(result) };
        }
    }
    // 公共字段跟随新版及删除；语义相同保留注释与格式，独有子键已在表合并中保留。
    if priority == MergePriority::Template {
        if let Some(selected) = selected {
            return Some(current.filter(|item| item_equal(item, selected)).unwrap_or(selected).clone());
        }
        if previous.is_some() { return None; }
    }
    if merge_policy::has_protected_children(overrides, path) {
        merge_policy::preserve(overrides, path);
        return current.cloned();
    }
    let same = |left: Option<&Item>, right: Option<&Item>| match (left, right) {
        (Some(left), Some(right)) => item_equal(left, right),
        (None, None) => true,
        _ => false,
    };
    if same(current, previous) {
        // 与 JSON 一致：当前已有值不随旧通用基线更新，仅补充缺少的新字段。
        return current.or(selected).cloned();
    }
    if previous.is_none() && same(current, selected) { return current.cloned(); }
    merge_policy::preserve(overrides, path);
    current.cloned()
}

// 普通表、点键与行内表按解析后的键段处理，数组与表数组仍为整体。
impl FieldValue for Item {
    fn fields(&self) -> Option<impl Iterator<Item = (&str, &Self)>> {
        self.as_table_like().map(|table| table.iter())
    }

    fn child(&self, key: &str) -> Option<&Self> { self.as_table_like()?.get(key) }
    fn same(&self, other: &Self) -> bool { item_equal(self, other) }
}

pub fn sync(
    config: &str, previous: Option<&str>, snippet: &str, protected: &[Vec<String>],
    priority: MergePriority, priority_overrides: &[PriorityOverride], mut preview: Option<&mut PreviewFields<'_>>,
) -> Result<(String, Overrides, Vec<PriorityOverride>)> {
    let current = parse_document(config)?;
    let selected = parse_document(snippet)?;
    if let Some(fields) = preview.as_deref_mut() {
        fields.locations = Some(FieldLocations {
            current: field_locations(&current)?, template: field_locations(&selected)?, after: Vec::new(),
        });
    }
    let current = current.into_mut();
    let selected = selected.into_mut();
    let rules = merge_policy::active_rules(Kind::Codex, priority_overrides, current.as_item(), selected.as_item())?;
    let previous = parse(previous.unwrap_or(""))?;
    let mut result = current.clone();
    let mut overrides = if priority == MergePriority::Current { protected.to_vec() } else { Vec::new() };
    merge_table(result.as_table_mut(), previous.as_table(), selected.as_table(), &[], &mut overrides, priority);
    // 来源始终取合并前的文档，保留自动保护路径下的独立选择。
    for rule in &rules {
        apply_rule(result.as_table_mut(), Some(current.as_table()), Some(selected.as_table()), &rule.path, rule)?;
    }
    let output = if table_equal(result.as_table(), current.as_table()) {
        config.to_owned()
    } else {
        result.to_string()
    };
    if let Some(fields) = preview {
        if let Some(original) = fields.original {
            let before = parse_document(original)?;
            fields.overwritten_paths = overwritten_paths(before.as_item(), current.as_item(), result.as_item());
        }
        let index = fields.locations.as_mut().ok_or("未生成 TOML 字段位置。")?;
        index.after = if output == config {
            index.current.clone()
        } else {
            field_locations(&parse_document(&output)?)?
        };
    }
    Ok((output, overrides, rules))
}

fn apply_rule(
    result: &mut dyn TableLike, current: Option<&dyn TableLike>, template: Option<&dyn TableLike>,
    path: &[String], rule: &PriorityOverride,
) -> Result<()> {
    let (key, rest) = path.split_first().ok_or_else(|| rule.conflict())?;
    let local = current.and_then(|table| table.get(key));
    let shared = template.and_then(|table| table.get(key));
    // 表与叶子发生冲突时停止本文件的合并，避免用单个值覆盖整组字段。
    for item in [local, shared].into_iter().flatten() {
        if item.as_table_like().is_some() == rest.is_empty() { return Err(rule.conflict()); }
    }
    if rest.is_empty() {
        match rule.source(local, shared) {
            None => { result.remove(key); }
            Some(value) if result.get(key).is_some_and(|old| item_equal(old, value)) => {}
            Some(value) => put_item(result, key, value.clone()),
        }
        return Ok(());
    }
    // 若基础合并已删除该表，只有实际恢复了所选字段才保留新建的父路径。
    let keep_empty = local.is_some() && result.get(key).is_some();
    if result.get(key).is_none() {
        // 克隆原表的样式并清空子项，仅为本次选中的字段重建必要路径。
        let Some(parent) = local.or(shared) else { return Ok(()); };
        let mut empty = parent.clone();
        empty.as_table_like_mut().ok_or_else(|| rule.conflict())?.clear();
        result.insert(key, empty);
    }
    let child = result.get_mut(key).and_then(Item::as_table_like_mut).ok_or_else(|| rule.conflict())?;
    apply_rule(child, local.and_then(Item::as_table_like), shared.and_then(Item::as_table_like), rest, rule)?;
    if !keep_empty && child.is_empty() { result.remove(key); }
    Ok(())
}

// 解析器提供 UTF-8 字节区间，编辑器按逻辑行定位，结束偏移为开区间。
fn field_locations(doc: &ImDocument<&str>) -> Result<Vec<FieldLocation>> {
    let starts: Vec<_> = std::iter::once(0)
        .chain(doc.raw().match_indices('\n').map(|(index, _)| index + 1)).collect();
    let mut fields = Vec::new();
    collect_locations(doc.as_table(), &[], &starts, &mut fields)?;
    // 同行字段按字节位置排序后增量换算列号，避免反复扫描很长的行内表。
    fields.sort_by_key(|field| field.start_column);
    let mut offset = 0;
    let mut column = 0;
    for field in &mut fields {
        let start = starts[field.start_line - 1];
        if offset < start {
            offset = start;
            column = 0;
        }
        column += doc.raw()[offset..field.start_column].encode_utf16().count();
        offset = field.start_column;
        field.start_column = column;
    }
    Ok(fields)
}

fn collect_locations(
    table: &dyn TableLike, parent: &[String], starts: &[usize], fields: &mut Vec<FieldLocation>,
) -> Result<()> {
    let line = |offset| starts.partition_point(|start| *start <= offset);
    for (name, item) in table.iter() {
        let path: Vec<_> = parent.iter().cloned().chain(std::iter::once(name.to_owned())).collect();
        if let Some(child) = item.as_table_like() {
            collect_locations(child, &path, starts, fields)?;
            continue;
        }
        let span = item.span().ok_or_else(|| format!("无法定位 TOML 字段：{path:?}"))?;
        if let Some(tables) = item.as_array_of_tables() {
            // 同一表数组可与其他表交错出现，每个独立区间共用一条规则。
            for entry in tables.iter() {
                let range = entry.span().ok_or_else(|| format!("无法定位 TOML 表数组：{path:?}"))?;
                fields.push(FieldLocation {
                    path: path.clone(), start_line: line(range.start), start_column: range.start,
                    end_line: line(range.end.saturating_sub(1)), array: true,
                });
            }
        } else {
            let key = table.get_key_value(name).and_then(|(key, _)| key.span())
                .ok_or_else(|| format!("无法定位 TOML 键：{path:?}"))?;
            fields.push(FieldLocation {
                path, start_line: line(key.start), start_column: key.start,
                end_line: line(span.end.saturating_sub(1)), array: item.is_array(),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_policy::rule;
    use MergePriority::{Current, Template};

    #[test]
    fn explicit_sources_survive_default_changes_and_reset() {
        let local = "model = 'local'\nmodel_reasoning_effort = 'medium'\nmodel_verbosity = 'low'\n";
        let shared = "model = 'shared'\nmodel_reasoning_effort = 'high'\nmodel_verbosity = 'medium'\n";
        let rules = [rule(&["model"], Current), rule(&["model_reasoning_effort"], Template)];
        for priority in [Template, Current, Template] {
            let output = sync(local, None, shared, &[], priority, &rules, None).unwrap().0;
            let doc = parse(&output).unwrap();
            assert_eq!(doc["model"].as_str(), Some("local"));
            assert_eq!(doc["model_reasoning_effort"].as_str(), Some("high"));
            assert_eq!(doc["model_verbosity"].as_str(), Some(if priority == Current { "low" } else { "medium" }));
            let reset = sync(local, None, shared, &[], priority, &[], None).unwrap().0;
            assert_eq!(reset, if priority == Current { local } else { shared });
        }
        let original = "# 原始内容\r\nmodel  = 'local' # 同值\r\n";
        assert_eq!(sync(original, None, original, &[], Template, &rules, None).unwrap().0, original);
    }

    #[test]
    fn preserved_fields_keep_comments_when_siblings_change() {
        let current = "# 开头\n'model'  = 'local' # 保留\n# 兄弟项\nnext = 1 # 注释\n";
        let shared = "model = 'shared'\nnext = 2\n";
        let rules = [rule(&["model"], Current)];
        let output = sync(current, None, shared, &[], Template, &rules, None).unwrap().0;
        assert_eq!(output, current.replace("next = 1", "next = 2"));
    }

    #[test]
    fn protected_parent_dotted_keys_inline_tables_and_arrays() {
        let local = "a = {b=1, c=0}\n'a.b'=3\nb=4\narr=[1]\n[[jobs]]\nid=1\n";
        let shared = "a.b=2\na.c=2\n'a.b'=0\nb=5\narr=[]\n[[jobs]]\nid=2\n";
        let protected = vec![vec!["a".into()]];
        let rules = [rule(&["a","b"], Template), rule(&["a.b"], Current), rule(&["arr"], Template),
            rule(&["jobs"], Template)];
        let output = sync(local, None, shared, &protected, Current, &rules, None).unwrap().0;
        let doc = parse(&output).unwrap();
        assert_eq!(doc["a"]["b"].as_integer(), Some(2));
        assert_eq!(doc["a"]["c"].as_integer(), Some(0));
        assert_eq!(doc["a.b"].as_integer(), Some(3));
        assert_eq!(doc["b"].as_integer(), Some(4));
        assert!(doc["arr"].as_array().unwrap().is_empty());
        assert_eq!(doc["jobs"][0]["id"].as_integer(), Some(2));
        let output = sync("", None, shared, &protected, Current, &rules, None).unwrap().0;
        assert_eq!(parse(&output).unwrap()["a"].as_table_like().unwrap().len(), 1);
        for path in [&["a"][..], &["arr","0"], &["jobs","id"], &["b","child"]] {
            assert!(sync(local, None, shared, &[], Current, &[rule(path, Template)], None).is_err());
        }
    }

    #[test]
    fn missing_parent_is_created_only_for_restored_values() {
        let shared = "[parent]\nx=1\ny=2\n";
        let path = ["parent","x"];
        let local = [rule(&path, Current)];
        let remote = [rule(&path, Template)];
        let output = sync("", None, shared, &[], Template, &local, None).unwrap().0;
        let doc = parse(&output).unwrap();
        assert!(doc["parent"].get("x").is_none());
        assert_eq!(doc["parent"]["y"].as_integer(), Some(2));
        let output = sync(shared, Some(shared), "", &[], Template, &local, None).unwrap().0;
        let doc = parse(&output).unwrap();
        assert_eq!(doc["parent"]["x"].as_integer(), Some(1));
        assert!(doc["parent"].get("y").is_none());
        assert_eq!(sync(shared, Some(shared), "", &[], Template, &remote, None).unwrap().0, "");
        assert_eq!(sync("", None, "[parent]\nx=1\n", &[], Template, &local, None).unwrap().0, "");
        let output = sync(shared, Some(shared), "", &[], Current, &remote, None).unwrap().0;
        assert!(parse(&output).unwrap()["parent"].get("x").is_none());
        let output = sync(&output, Some(shared), shared, &[], Current, &remote, None).unwrap().0;
        assert_eq!(parse(&output).unwrap()["parent"]["x"].as_integer(), Some(1));
    }

    #[test]
    fn restored_fields_keep_their_previous_table_position() {
        let original = "[mcp_servers.cunzhi]\ntype = 'stdio'\nstartup_timeout_sec = 43200\ntool_timeout_sec = 43200\ndefault_tools_approval_mode = 'approve'\nrequired = true\n";
        let current = "[mcp_servers.cunzhi]\ntype = 'stdio'\nstartup_timeout_sec = 43200\nrequired = true\n";
        let output = sync(current, Some(original), original, &[], MergePriority::Template, &[], None).unwrap().0;
        let positions = ["startup_timeout_sec", "tool_timeout_sec", "default_tools_approval_mode", "required"]
            .map(|key| output.find(key).unwrap());
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]), "{output}");
    }

    #[test]
    fn restored_fields_do_not_reorder_existing_custom_fields() {
        let original = "[server]\nlast = 1\nremoved = 2\nfirst = 3\n";
        let current = "[server]\nfirst = 3\nlast = 1\n";
        let output = sync(current, Some(original), original, &[], MergePriority::Template, &[], None).unwrap().0;
        assert!(output.find("first").unwrap() < output.find("last").unwrap(), "{output}");
        assert!(output.find("removed").unwrap() < output.find("first").unwrap(), "{output}");
    }

    #[test]
    fn preview_locations_follow_utf8_crlf_and_array_tables() {
        let local = "# 中文\r\n'键.名' = '''一\r\n二'''\r\npair = { left=1, right=1 }\r\n[[jobs]]\r\nid=1\r\n[other]\r\na=2\r\n[[jobs]]\r\nid=2\r\n";
        let mut preview = PreviewFields::default();
        let output = sync(local, None, "added=[1,2]\n", &[], Template, &[], Some(&mut preview)).unwrap().0;
        let index = preview.locations.unwrap();
        let positions: Vec<_> = index.current.iter().map(|f| (f.path.join("/"),f.start_line,f.end_line,f.array)).collect();
        for (path,start,end,array) in [("键.名",2,3,false),("pair/left",4,4,false),("pair/right",4,4,false),
            ("jobs",5,6,true),("other/a",8,8,false),("jobs",9,10,true)] {
            assert!(positions.contains(&(path.into(),start,end,array)), "{positions:?}");
        }
        let added = index.after.iter().find(|f| f.path == ["added"]).unwrap();
        assert!(added.array && output.lines().nth(added.start_line - 1).unwrap().contains("added"));
        assert_eq!(index.template[0].start_line, 1);
    }
}
