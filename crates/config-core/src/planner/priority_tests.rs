use super::*;
use crate::{merge_policy::rule, repository::Store, Engine};
use serde_json::{json, Value};
use std::{fs, path::PathBuf};
use MergePriority::{Current, Template as Shared};

// 每个用例拥有独立的配置、profile 和数据库，重开时继续使用同一目录。
struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("panel-priority-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("codex")).unwrap();
        fs::create_dir(root.join("claude")).unwrap();
        fs::write(root.join("profile.ps1"), "# 测试配置\r\n").unwrap();
        Self(root)
    }

    fn open(&self) -> Engine {
        let paths = Paths {
            profile: self.0.join("profile.ps1"), shell_profile: crate::model::ShellProfile::PowerShell,
            codex_root: self.0.join("codex"),
            claude_root: self.0.join("claude"), codex_base: self.0.join("codex/config.toml"),
            data: self.0.join("data"),
        };
        Engine {
            store: Store::open(&paths.data).unwrap(), paths, ast_cache: None,
            historical_paths: None, read_targets: Default::default(), preview: None,
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("清理独立的字段优先级测试目录");
    }
}

fn prepare(engine: &mut Engine, change: Value) -> Result<Preparation> {
    let state = engine.store.load()?;
    engine.prepare(ChangeRequest {
        expected_revision: state.revision, expected_layout_revision: state.layout_revision,
        change: serde_json::from_value(change).unwrap(),
    })
}

fn ready(engine: &mut Engine, change: Value) -> Preview {
    match prepare(engine, change).unwrap() {
        Preparation::Ready(preview) => preview,
        Preparation::Unchanged { notices } => panic!("预期有变更：{notices:?}"),
    }
}

fn apply(engine: &mut Engine, change: Value) -> Bootstrap {
    let preview = ready(engine, change);
    engine.commit(&preview.id).unwrap().snapshot.unwrap()
}

fn save_template(id: Option<&str>, content: &str) -> Value {
    json!({"type":"saveTemplate","name":"测试","kind":"claude","id":id,"content":content})
}

fn create(name: &str, id: &str, content: &str, rules: &[PriorityOverride]) -> Value {
    json!({"type":"createAlias","kind":"claude","name":name,"content":content,"templateId":id,
        "mergePriority":"template","priorityOverrides":rules})
}

fn save(entry: &ConfigEntry, id: Option<&str>, content: &str) -> Value {
    json!({"type":"saveConfig","id":entry.id,"expectedHash":entry.hash,
        "content":content,"templateId":id,"mergePriority":"template"})
}

#[test]
fn rename_preserves_shared_commands_and_raw_content_while_windows_files_are_busy() {
    use std::{os::windows::fs::OpenOptionsExt, thread, time::Duration};
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    let sandbox = Sandbox::new();
    let mut engine = sandbox.open();
    let template = apply(&mut engine, json!({
        "type":"saveTemplate", "kind":"codex", "name":"测试", "content":"model = 'shared'"
    }));
    let id = &template.state.templates[0].id;
    apply(&mut engine, json!({
        "type":"createAlias", "kind":"codex", "name":"星见雅1", "content":"model = 'shared'",
        "templateId":id, "mergePriority":"template"
    }));
    let source = engine.paths.codex_root.join("config.星见雅1.toml");
    let target = engine.paths.codex_root.join("config.星见雅.toml");
    let profile = |name: &str, path: &Path| {
        let path = path.to_str().unwrap().replace('\'', "''");
        format!("# 本机入口\r\nRegister-CodexCommand codex-{name} '{path}' # 主入口\r\n\
            Register-CodexCommand codex-备用 '{path}'\r\nSet-Alias codex-taken Get-Date\r\n")
    };
    let original = profile("星见雅1", &source);
    fs::write(&engine.paths.profile, &original).unwrap();
    // 打开前已有本地编辑。仅改名须保留 BOM、换行和实际正文，即使绑定使用通用优先。
    let raw = "\u{feff}model = 'local'\r\n";
    fs::write(&source, raw).unwrap();
    fs::write(&engine.paths.codex_base, "model = 'base'").unwrap();
    let _base_lock = fs::OpenOptions::new().read(true).share_mode(0).open(&engine.paths.codex_base).unwrap();
    let snapshot = engine.bootstrap().unwrap();
    let entry = &snapshot.inventory.configs[0];
    let mut request = save(entry, Some(id), "model = 'local'\n");
    request["name"] = json!("TAKEN");
    assert!(prepare(&mut engine, request.clone()).err().unwrap().contains("目标命令已经存在"));
    request["name"] = json!("星见雅");
    let preview = ready(&mut engine, request);
    assert!(preview.notices.is_empty());
    // 模拟 PowerShell 短暂读取 profile，允许校验但暂时禁止原子替换。
    let reader = fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&engine.paths.profile).unwrap();
    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(150));
        drop(reader);
    });
    let result = engine.commit(&preview.id);
    release.join().unwrap();
    let renamed = result.unwrap().snapshot.unwrap();
    let next = &renamed.inventory.configs[0];
    assert_eq!(next.aliases, ["codex-星见雅", "codex-备用"]);
    assert_eq!(renamed.state.bindings[0].config_id, next.id);
    assert_eq!(fs::read_to_string(&engine.paths.profile).unwrap(), profile("星见雅", &target));
    assert_eq!(fs::read_to_string(&target).unwrap(), raw);
    assert!(!source.exists());
    let restored = apply(&mut engine, json!({"type":"restoreBackup", "id":preview.id}));
    assert_eq!(restored.state.bindings[0].config_id, entry.id);
    assert_eq!(fs::read_to_string(&engine.paths.profile).unwrap(), original);
    assert_eq!(fs::read_to_string(source).unwrap(), raw);
    assert!(!target.exists());
}

#[test]
fn preview_create_reopen_save_and_sync_use_the_same_sources() {
    let sandbox = Sandbox::new();
    let mut engine = sandbox.open();
    let local = r#"{"model":"local","model_reasoning_effort":"medium","model_verbosity":"low"}"#;
    let shared = r#"{"model":"shared","model_reasoning_effort":"high","model_verbosity":"medium"}"#;
    let state = apply(&mut engine, save_template(None, shared)).state;
    let id = state.templates[0].id.as_str();
    let rules = [rule(&["model"], Current), rule(&["model_reasoning_effort"], Shared)];
    let preview = engine.preview_merge(Kind::Claude, local, Some(shared), None, Some(id), Shared, Some(&rules), Some("{}")).unwrap();
    assert_eq!(preview.overwritten_paths, [["model_reasoning_effort"], ["model_verbosity"]]);
    let first = apply(&mut engine, create("first", id, local, &rules));
    let entry = &first.inventory.configs[0];
    assert_eq!(fs::read_to_string(&entry.path).unwrap(), preview.after);
    assert_eq!(merge_json::parse(&preview.after).unwrap(),
        json!({"model":"local","model_reasoning_effort":"high","model_verbosity":"medium"}));
    drop(engine);

    let mut engine = sandbox.open();
    let reopened = engine.bootstrap().unwrap();
    assert_eq!(reopened.state.bindings[0].priority_overrides, rules);
    let changed = local.replace("local", "edited");
    let legacy = engine.preview_merge(Kind::Claude, &changed, Some(shared), Some(&entry.id), None, Shared, None, None).unwrap();
    assert!(legacy.overwritten_paths.is_empty());
    let mut request = save(entry, Some(id), &changed);
    let saved = apply(&mut engine, request.clone());
    assert_eq!(fs::read_to_string(&entry.path).unwrap(), legacy.after);
    assert_eq!(saved.state.bindings[0].priority_overrides, rules);
    request["expectedHash"] = json!(saved.inventory.configs[0].hash);
    request["mergePriority"] = json!("current");
    apply(&mut engine, request);
    let opposite = [rule(&["model"], Shared), rule(&["model_reasoning_effort"], Current)];
    let second = apply(&mut engine, create("second", id, local, &opposite));
    let other = second.inventory.configs.iter().find(|c| c.id != entry.id).unwrap();
    let updated = shared.replace("high", "highest").replace("shared", "new");
    let synced = apply(&mut engine, save_template(Some(id), &updated));
    let read = |entry: &ConfigEntry| merge_json::parse(&fs::read_to_string(&entry.path).unwrap()).unwrap();
    assert_eq!(read(entry), json!({"model":"edited","model_reasoning_effort":"highest","model_verbosity":"low"}));
    assert_eq!(read(other), json!({"model":"new","model_reasoning_effort":"medium","model_verbosity":"medium"}));
    // 同步正文未变，也要修复手改的通用字段；当前侧从本轮磁盘原文取值。
    fs::write(&entry.path, local).unwrap();
    let repeated = apply(&mut engine, save_template(Some(id), &updated));
    assert_eq!(read(entry)["model"], "local");
    assert_eq!(read(entry)["model_reasoning_effort"], "highest");
    let old = synced.state.bindings.iter().find(|b| b.config_id == entry.id).unwrap();
    let previous = repeated.state.bindings.iter().find(|b| b.config_id == entry.id).unwrap();
    assert_eq!(old.priority_overrides, previous.priority_overrides);
    fs::write(&entry.path, r#"{"model":{"inner":1}}"#).unwrap();
    let next = updated.replace("new", "next");
    let plan = ready(&mut engine, save_template(Some(id), &next));
    assert!(plan.notices.iter().any(|s| s.contains("first") && s.contains("model")));
    let after = engine.commit(&plan.id).unwrap().snapshot.unwrap();
    let skipped = after.state.bindings.iter().find(|b| b.config_id == entry.id).unwrap();
    assert_eq!(serde_json::to_value(previous).unwrap(), serde_json::to_value(skipped).unwrap());
    assert_eq!(read(other)["model"], "next");
    let current = after.inventory.configs.iter().find(|c| c.id == entry.id).unwrap();
    let error = prepare(&mut engine, save(current, Some(id), &read(entry).to_string())).err().unwrap();
    assert!(error.contains("first") && error.contains("model"));
}

#[test]
fn restored_value_clears_the_binding_before_the_next_sync() {
    let sandbox = Sandbox::new();
    let mut engine = sandbox.open();
    let shared = r#"{"model":"shared","other":2}"#;
    let local = r#"{"model":"local","other":1}"#;
    let restored = r#"{"model":"shared","other":1}"#;
    let state = apply(&mut engine, save_template(None, shared)).state;
    let id = state.templates[0].id.as_str();
    let rules = [rule(&["model"], Current), rule(&["other"], Current)];
    let initial = apply(&mut engine, create("restore", id, local, &rules));
    let entry = &initial.inventory.configs[0];
    let preview = engine.preview_merge(Kind::Claude, restored, Some(shared), Some(&entry.id),
        Some(id), Shared, Some(&rules), Some(local)).unwrap();
    assert_eq!(preview.priority_overrides, rules[1..]);
    assert!(preview.overwritten_paths.is_empty());
    // 即使实时预览尚未返回，持有旧规则的保存请求也应清理已恢复的字段。
    let mut request = save(entry, Some(id), restored);
    request["priorityOverrides"] = json!(rules);
    let plan = ready(&mut engine, request);
    assert_eq!(plan.priority_changes.len(), 1);
    assert_eq!(plan.priority_changes[0].path, ["model"]);
    assert_eq!(plan.priority_changes[0].after, None);
    engine.commit(&plan.id).unwrap();
    drop(engine);
    let mut engine = sandbox.open();
    assert_eq!(engine.bootstrap().unwrap().state.bindings[0].priority_overrides, rules[1..]);
    let updated = apply(&mut engine, save_template(Some(id), r#"{"model":"new","other":3}"#));
    assert_eq!(merge_json::parse(&fs::read_to_string(&entry.path).unwrap()).unwrap(), json!({"model":"new","other":1}));
    assert_eq!(updated.state.bindings[0].priority_overrides, rules[1..]);
    // 通用值追平本地值时同样释放规则，下一轮即可跟随新值。
    let equal = apply(&mut engine, save_template(Some(id), r#"{"model":"new","other":1}"#));
    assert!(equal.state.bindings[0].priority_overrides.is_empty());
    apply(&mut engine, save_template(Some(id), shared));
    assert_eq!(merge_json::parse(&fs::read_to_string(&entry.path).unwrap()).unwrap(), merge_json::parse(shared).unwrap());
}

#[test]
fn rule_only_changes_are_guarded_restorable_and_isolated_by_template() {
    let sandbox = Sandbox::new();
    let mut engine = sandbox.open();
    let content = "{\r\n  \"same\": 1\r\n}\r\n";
    let state = apply(&mut engine, save_template(None, content)).state;
    let id = state.templates[0].id.as_str();
    let initial = apply(&mut engine, create("original", id, content, &[]));
    let entry = &initial.inventory.configs[0];
    let timestamp = || fs::metadata(&entry.path).unwrap().modified().unwrap();
    let original_time = timestamp();
    let mut request = save(entry, Some(id), content);
    let rules = [rule(&["same"], Shared)];
    request["priorityOverrides"] = json!(rules);
    let preview = ready(&mut engine, request.clone());
    assert!(preview.files.is_empty());
    assert_eq!(preview.priority_changes.len(), 1);
    assert_eq!(preview.priority_changes[0].before, None);
    assert_eq!(preview.priority_changes[0].after, Some(Shared));
    let outcome = engine.commit(&preview.id).unwrap();
    assert_eq!(engine.commit(&preview.id).unwrap().id, outcome.id);
    assert_eq!(timestamp(), original_time);
    assert_eq!(fs::read(&entry.path).unwrap(), content.as_bytes());
    assert!(matches!(prepare(&mut engine, request.clone()).unwrap(), Preparation::Unchanged { .. }));
    let mut clear = request.clone();
    clear["priorityOverrides"] = json!([]);
    let cleared = apply(&mut engine, clear.clone());
    assert!(cleared.state.bindings[0].priority_overrides.is_empty());
    let restore = ready(&mut engine, json!({"type":"restoreBackup","id":cleared.history[0].id}));
    assert!(restore.files.is_empty());
    assert_eq!(restore.priority_changes[0].after, Some(Shared));
    let restored = engine.commit(&restore.id).unwrap().snapshot.unwrap();
    assert_eq!(restored.state.bindings[0].priority_overrides, rules);
    assert_eq!(timestamp(), original_time);
    request["name"] = json!("renamed");
    let renamed = apply(&mut engine, request);
    let renamed_entry = &renamed.inventory.configs[0];
    assert_ne!(renamed_entry.id, entry.id);
    assert_eq!(renamed.state.bindings[0].config_id, renamed_entry.id);
    assert_eq!(renamed.state.bindings[0].priority_overrides, rules);
    let mut second = save_template(None, content);
    second["name"] = json!("另一份");
    let templates = apply(&mut engine, second).state.templates;
    let other_id = &templates.iter().find(|t| t.id != id).unwrap().id;
    let rebound = apply(&mut engine, save(renamed_entry, Some(other_id), content));
    assert!(rebound.state.bindings[0].priority_overrides.is_empty());
    let unbound = apply(&mut engine, save(renamed_entry, None, content));
    assert!(unbound.state.bindings.is_empty());
    let pending = ready(&mut engine, save(renamed_entry, Some(id), content));
    fs::write(&renamed_entry.path, "{}").unwrap();
    assert!(engine.commit(&pending.id).is_err());
    assert!(prepare(&mut engine, save(renamed_entry, Some(id), content)).is_err());
    assert_eq!(fs::read_to_string(&renamed_entry.path).unwrap(), "{}");
    assert!(engine.store.load().unwrap().bindings.is_empty());
}
