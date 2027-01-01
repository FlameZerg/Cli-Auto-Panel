use super::*;
use crate::repository::Store;
use serde_json::{json, Value};
use std::{fs, path::PathBuf};
use tempfile::TempDir;

// 每台“机器”有独立的配置根目录、shell 和 SQLite，测试不读取用户目录。
struct Machine(TempDir, ShellProfile);

impl Machine {
    fn new(shell: ShellProfile) -> Self {
        let folder = tempfile::tempdir().unwrap();
        for name in [".codex", ".claude", "data"] {
            fs::create_dir(folder.path().join(name)).unwrap();
        }
        if shell == ShellProfile::PowerShell {
            fs::write(folder.path().join("profile.ps1"), "\u{feff}# 本机启动器\r\n").unwrap();
        }
        Self(folder, shell)
    }

    fn open(&self) -> Engine {
        let root = self.0.path();
        let paths = Paths {
            shell_profile: self.1, data: root.join("data"),
            profile: root.join(if self.1 == ShellProfile::Zsh { ".zshrc" } else { "profile.ps1" }),
            codex_root: root.join(".codex"), claude_root: root.join(".claude"),
            codex_base: root.join(".codex/config.toml"),
        };
        Engine {
            store: Store::open(&paths.data).unwrap(), paths, ast_cache: None,
            historical_paths: None, read_targets: Default::default(), preview: None,
        }
    }

    fn package(&self) -> PathBuf { self.0.path().join("全部数据.capbackup") }
}

fn preferences() -> PanelPreferences {
    PanelPreferences {
        theme: "light".into(), palette: "jade".into(), language: "zh".into(),
        zoom_percent: 100, auto_sort_configs: false,
    }
}

fn custom() -> PanelPreferences {
    PanelPreferences {
        theme: "dark".into(), palette: "ocean".into(), language: "en".into(),
        zoom_percent: 130, auto_sort_configs: true,
    }
}

fn request(engine: &Engine) -> TransferRequest {
    let state = engine.store.load().unwrap();
    TransferRequest {
        expected_revision: state.revision, expected_layout_revision: state.layout_revision,
        preferences: state.preferences.unwrap_or_else(preferences),
    }
}

fn change(engine: &Engine, change: Value) -> ChangeRequest {
    let snapshot = request(engine);
    ChangeRequest {
        expected_revision: snapshot.expected_revision,
        expected_layout_revision: snapshot.expected_layout_revision,
        change: serde_json::from_value(change).unwrap(),
    }
}

fn ready(result: Result<Preparation>) -> Preview {
    match result.unwrap() {
        Preparation::Ready(preview) => preview,
        Preparation::Unchanged { .. } => panic!("预期有待提交的变更"),
    }
}

fn apply(engine: &mut Engine, action: Value) -> Bootstrap {
    let preview = ready(engine.prepare(change(engine, action)));
    engine.commit(&preview.id).unwrap().snapshot.unwrap()
}

fn create(engine: &mut Engine, name: &str, content: &str) -> Bootstrap {
    apply(engine, json!({"type":"createAlias","name":name,"kind":"codex","content":content}))
}

fn export(engine: &mut Engine, file: &Path) {
    engine.export_bundle(file, request(engine)).unwrap();
}

fn unchanged(engine: &mut Engine, file: &Path) {
    assert!(matches!(engine.prepare_import(file, request(engine)).unwrap(), Preparation::Unchanged { .. }));
    assert!(engine.preview.is_none());
}

#[test]
fn zsh_import_preview_overwrite_repeat_and_undo_are_atomic() {
    let source = Machine::new(ShellProfile::Zsh);
    let mut from = source.open();
    create(&mut from, "共同", "model = 'C:/models/local'");
    create(&mut from, "新增", "url = 'https://example.org'");
    let file = source.package();
    export(&mut from, &file);
    unchanged(&mut from, &file);

    let target = Machine::new(ShellProfile::Zsh);
    let mut to = target.open();
    create(&mut to, "共同", "model = 'old'");
    let original = create(&mut to, "本机", "x = 1");
    let old = to.paths.codex_root.join("config.共同.toml");
    let new = to.paths.codex_root.join("config.新增.toml");
    let preview = ready(to.prepare_import(&file, request(&to)));
    let summary = preview.transfer.unwrap();
    assert_eq!(summary.source, "macOS");
    assert_eq!((summary.added, summary.updated, summary.reused), (1, 1, 0));
    assert_eq!(preview.notices.len(), 1);
    assert!(!preview.notices[0].contains("C:/models"));
    assert!(!new.exists());
    assert_eq!(fs::read_to_string(&old).unwrap(), "model = 'old'");
    to.discard_preview(&preview.id);
    assert!(to.commit(&preview.id).is_err());

    let preview = ready(to.prepare_import(&file, request(&to)));
    fs::write(&old, "model = 'concurrent'").unwrap();
    assert!(to.commit(&preview.id).is_err());
    assert!(!new.exists());
    assert_eq!(to.store.load().unwrap().revision, original.state.revision);
    let preview = ready(to.prepare_import(&file, request(&to)));
    let after = to.commit(&preview.id).unwrap().snapshot.unwrap();
    assert_eq!(after.inventory.configs.len(), 3);
    assert_eq!(after.history.len(), original.history.len() + 1);
    assert_eq!(fs::read_to_string(&old).unwrap(), "model = 'C:/models/local'");
    assert!(new.is_file());
    assert!(!to.paths.profile.exists());
    assert_eq!(to.commit(&preview.id).unwrap().id, preview.id);
    unchanged(&mut to, &file);

    let restored = apply(&mut to, json!({"type":"restoreBackup","id":preview.id}));
    assert_eq!(restored.inventory.configs.len(), 2);
    assert!(!new.exists());
    assert_eq!(fs::read_to_string(old).unwrap(), "model = 'concurrent'");
    assert_eq!(fs::read_to_string(to.paths.codex_root.join("config.本机.toml")).unwrap(), "x = 1");
}

#[cfg(windows)]
#[test]
fn windows_to_zsh_and_back_preserves_raw_files_bindings_order_and_commands() {
    let source = Machine::new(ShellProfile::PowerShell);
    let mut from = source.open();
    let path = from.paths.codex_root.join("config.研发.toml");
    let raw = "\u{feff}model = '外部修改'\r\nx = 1\r\n";
    fs::write(&path, raw).unwrap();
    apply(&mut from, json!({"type":"importConfig","kind":"codex","path":path}));
    let quoted = path.to_str().unwrap().replace('\'', "''");
    fs::write(&from.paths.profile, format!("\u{feff}# 本机专用注释\r\nRegister-CodexCommand codex-研发 '{quoted}'\r\nRegister-CodexCommand codex-extra '{quoted}'\r\n")).unwrap();
    fs::write(&from.paths.codex_base, "secret = '默认文件标记'").unwrap();
    fs::write(from.paths.claude_root.join("settings.local.json"), "本地配置标记").unwrap();
    for (kind, content) in [("codex", "model = '通用'"), ("claude", r#"{"model":"shared"}"#)] {
        apply(&mut from, json!({"type":"saveTemplate","kind":kind,"name":"同名模板","content":content}));
    }
    let state = from.store.load().unwrap();
    let template = state.templates.iter().find(|t| t.kind == Kind::Claude).unwrap();
    let saved = apply(&mut from, json!({
        "type":"createAlias","kind":"claude","name":"项目","content":"{\"model\":\"local\"}",
        "templateId":template.id,"mergePriority":"template",
        "priorityOverrides":[{"path":["model"],"priority":"current"}]
    }));
    let claude = saved.inventory.configs.iter().find(|entry| entry.kind == Kind::Claude).unwrap();
    let external = "{\r\n  \"model\": \"external\"\r\n}\r\n";
    fs::write(&claude.path, external).unwrap();
    let group = from.update_layout(change(&from, json!({"type":"saveConfigGroup","kind":"claude","name":"工作"}))).unwrap();
    from.update_layout(change(&from, json!({"type":"assignConfigGroup","configId":claude.id,"groupId":group.config_groups[0].id}))).unwrap();
    from.update_layout(change(&from, json!({"type":"reorderConfigs","order":[claude.id]}))).unwrap();
    from.update_layout(change(&from, json!({"type":"savePreferences","preferences":custom()}))).unwrap();
    let file = source.package();
    export(&mut from, &file);
    let wire = fs::read_to_string(&file).unwrap();
    for private in ["默认文件标记", "本机专用注释", "本地配置标记", &claude.id, source.0.path().file_name().unwrap().to_str().unwrap()] {
        assert!(!wire.contains(private));
    }
    unchanged(&mut from, &file);

    let middle = Machine::new(ShellProfile::Zsh);
    let mut mac = middle.open();
    let preview = ready(mac.prepare_import(&file, request(&mac)));
    let summary = preview.transfer.as_ref().unwrap();
    assert_eq!(summary.source, "Windows");
    assert_eq!((summary.added, summary.templates, summary.bindings, summary.groups), (2, 2, 1, 1));
    let template_paths = ["通用配置库 / Codex / 同名模板", "通用配置库 / Claude / 同名模板"];
    for path in template_paths { assert!(preview.files.iter().any(|f| f.path == path)); }
    assert_eq!(preview.priority_changes.len(), 1);
    let imported = mac.commit(&preview.id).unwrap().snapshot.unwrap();
    assert_eq!(imported.history.len(), 1);
    assert_eq!(imported.state.preferences, Some(custom()));
    let bound = &imported.state.bindings[0];
    assert_ne!(bound.config_id, claude.id);
    assert_ne!(bound.template_id, template.id);
    assert_eq!(bound.last_hash, saved.state.bindings[0].last_hash);
    assert_eq!(bound.applied_content, template.content);
    assert_eq!(bound.priority_overrides, saved.state.bindings[0].priority_overrides);
    assert_eq!(bound.merge_priority, MergePriority::Template);
    assert_eq!(imported.state.config_groups[0].config_ids, [bound.config_id.clone()]);
    assert_eq!(imported.state.config_order[0], bound.config_id);
    assert_eq!(fs::read_to_string(bound.config_path.as_ref().unwrap()).unwrap(), external);
    assert_eq!(fs::read_to_string(mac.paths.codex_root.join("config.研发.toml")).unwrap(), raw);
    assert!(!mac.paths.profile.exists());
    drop(mac);
    let mut mac = middle.open();
    unchanged(&mut mac, &file);
    export(&mut mac, &middle.package());
    // 撤销整包时两个同名模板的只读预览也要有独立路径。
    let undo = ready(mac.prepare(change(&mac, json!({"type":"restoreBackup","id":preview.id}))));
    for path in template_paths {
        assert!(undo.files.iter().any(|f| f.path == path && f.action == "删除模板" && !f.before.is_empty()));
    }
    mac.discard_preview(&undo.id);

    for bundle in [&file, &middle.package()] {
        let destination = Machine::new(ShellProfile::PowerShell);
        let mut to = destination.open();
        let preview = ready(to.prepare_import(bundle, request(&to)));
        let after = to.commit(&preview.id).unwrap().snapshot.unwrap();
        let codex = after.inventory.configs.iter().find(|entry| entry.kind == Kind::Codex).unwrap();
        assert_eq!(codex.aliases, ["codex-研发", "codex-extra"]);
        assert_eq!(after.state.imports.len(), 1);
        assert_eq!(after.state.imports[0].path, codex.path);
        assert_eq!(after.state.preferences, Some(custom()));
        let shell = fs::read_to_string(&to.paths.profile).unwrap();
        assert!(shell.starts_with("\u{feff}# 本机启动器\r\n"));
        assert!(shell.contains("function claude-项目"));
        assert!(shell.contains(to.paths.codex_root.to_str().unwrap()));
        unchanged(&mut to, bundle);
        let restored = apply(&mut to, json!({"type":"restoreBackup","id":preview.id}));
        assert!(restored.inventory.configs.is_empty());
        assert_eq!(restored.state.preferences, Some(preferences()));
        assert_eq!(fs::read_to_string(&to.paths.profile).unwrap(), "\u{feff}# 本机启动器\r\n");
    }
}

#[test]
fn malformed_bundles_and_conflicts_leave_existing_files_alone() {
    let source = Machine::new(ShellProfile::Zsh);
    let mut from = source.open();
    create(&mut from, "work", "a = 1");
    let file = source.package();
    export(&mut from, &file);
    let bytes = fs::read(&file).unwrap();
    let original = String::from_utf8(bytes.clone()).unwrap();
    assert!(TransferData::decode(original.replace("a = 1", "a = 2").as_bytes()).is_err());
    assert!(TransferData::decode(original.replace("\"version\":1", "\"version\":2").as_bytes()).is_err());
    assert!(TransferData::decode(&bytes[..bytes.len() - 1]).is_err());
    let mut data = TransferData::decode(&bytes).unwrap();
    for name in ["config../outside.toml", "config..\\outside.toml", "config.auto.toml", "config.toml", "settings.local.json"] {
        data.configs[0].filename = name.into();
        assert!(data.encode().is_err());
    }
    assert_eq!(package::name_key("École"), package::name_key("e\u{301}cole"));
    let target = Machine::new(ShellProfile::Zsh);
    let mut to = target.open();
    // 迁移文件有其他硬链接时，读取和覆盖都必须提前停止。
    let linked = target.package();
    fs::hard_link(&file, &linked).unwrap();
    assert!(to.prepare_import(&linked, request(&to)).is_err());
    assert!(to.export_bundle(&linked, request(&to)).is_err());
    assert_eq!(fs::read(&file).unwrap(), bytes);
    fs::remove_file(&linked).unwrap();
    let dest = to.paths.codex_root.join("config.work.toml");
    fs::write(&dest, "a = 9").unwrap();
    assert!(to.prepare_import(&file, request(&to)).is_err());
    assert_eq!(fs::read_to_string(&dest).unwrap(), "a = 9");
    fs::remove_file(&dest).unwrap();
    let preview = ready(to.prepare_import(&file, request(&to)));
    fs::write(to.paths.codex_root.join("config.WORK.toml"), "a = 9").unwrap();
    assert!(to.commit(&preview.id).is_err());
    assert_eq!(to.store.load().unwrap().revision, 0);
    assert!(!journal::pending(&to.paths.data).unwrap());
}

#[test]
fn mac_rename_preserves_extra_windows_commands_and_blocks_duplicate_import() {
    let source = Machine::new(ShellProfile::Zsh);
    let mut from = source.open();
    create(&mut from, "work", "active = true");
    let file = source.package();
    export(&mut from, &file);
    // 额外的 Windows 命令在 macOS 只保存于登记记录，不出现在 zsh 中。
    let mut data = TransferData::decode(&fs::read(&file).unwrap()).unwrap();
    data.source = "Windows".into();
    data.configs[0].registration.aliases.push("codex-extra".into());
    fs::write(&file, data.encode().unwrap()).unwrap();
    let target = Machine::new(ShellProfile::Zsh);
    let mut to = target.open();
    let preview = ready(to.prepare_import(&file, request(&to)));
    let imported = to.commit(&preview.id).unwrap().snapshot.unwrap();
    let entry = &imported.inventory.configs[0];
    apply(&mut to, json!({
        "type":"saveConfig", "id":entry.id, "name":"dev", "content":"active = true", "expectedHash":entry.hash
    }));
    export(&mut to, &target.package());
    let renamed = TransferData::decode(&fs::read(target.package()).unwrap()).unwrap();
    assert_eq!(renamed.configs[0].registration.aliases, ["codex-dev", "codex-extra"]);
    unchanged(&mut to, &target.package());

    let other = Machine::new(ShellProfile::Zsh);
    let mut collision = other.open();
    create(&mut collision, "extra", "active = false");
    export(&mut collision, &other.package());
    let error = to.prepare_import(&other.package(), request(&to)).err().unwrap();
    assert!(error.contains("codex-extra"));
    assert!(!to.paths.codex_root.join("config.extra.toml").exists());
}

#[test]
fn template_conflict_outside_package_and_preference_only_undo() {
    let first = Machine::new(ShellProfile::Zsh);
    let second = Machine::new(ShellProfile::Zsh);
    let mut from = first.open();
    let mut to = second.open();
    let file = first.package();
    export(&mut from, &file);
    unchanged(&mut to, &file);
    from.export_bundle(&file, TransferRequest { preferences: custom(), ..request(&from) }).unwrap();
    let preview = ready(to.prepare_import(&file, request(&to)));
    assert!(preview.files.is_empty());
    to.commit(&preview.id).unwrap();
    unchanged(&mut to, &file);
    let restored = apply(&mut to, json!({"type":"restoreBackup","id":preview.id}));
    assert_eq!(restored.state.preferences, Some(preferences()));
    apply(&mut from, json!({"type":"saveTemplate","name":"共享","kind":"codex","content":"a=2"}));
    let local = apply(&mut to, json!({"type":"saveTemplate","name":"共享","kind":"codex","content":"a=1"}));
    apply(&mut to, json!({"type":"createAlias","name":"本机","kind":"codex","content":"","templateId":local.state.templates[0].id}));
    export(&mut from, &file);
    assert!(to.prepare_import(&file, request(&to)).is_err());
    assert_eq!(to.store.load().unwrap().templates[0].content, "a=1");
}

#[test]
fn legacy_database_and_backup_keep_their_original_meaning() {
    let machine = Machine::new(ShellProfile::Zsh);
    let dir = machine.0.path().join("data");
    let id = uuid::Uuid::new_v4().to_string();
    // 旧版业务状态和历史都没有布局版本、偏好和新引入的迁移字段。
    let old = json!({"revision":0,"templates":[],"bindings":[]});
    let current = json!({"revision":1,"templates":[
        {"id":"old-id","kind":"codex","name":"旧模板","content":"a=1","revision":1}
    ],"bindings":[]});
    let db = rusqlite::Connection::open(dir.join("panel.sqlite3")).unwrap();
    db.execute_batch("CREATE TABLE panel_state(id INTEGER PRIMARY KEY,revision INTEGER,body TEXT)").unwrap();
    db.execute("INSERT INTO panel_state VALUES(1,1,?1)", [current.to_string()]).unwrap();
    drop(db);
    fs::create_dir(dir.join("history")).unwrap();
    let manifest = json!({"id":id,"label":"保存模板","createdAt":"2025-01-02T03:04:05Z",
        "beforeState":old,"afterState":current,"files":[],"notices":[]});
    fs::write(dir.join("history").join(format!("{id}.json")), manifest.to_string()).unwrap();
    let mut engine = machine.open();
    export(&mut engine, &machine.package());
    unchanged(&mut engine, &machine.package());
    let restored = apply(&mut engine, json!({"type":"restoreBackup","id":id}));
    assert!(restored.state.templates.is_empty());
    let preview = ready(engine.prepare_import(&machine.package(), request(&engine)));
    let result = engine.commit(&preview.id).unwrap().snapshot.unwrap();
    assert_eq!(result.state.templates[0].name, "旧模板");
    assert_ne!(result.state.templates[0].id, "old-id");
    assert_eq!(result.state.template_order, [result.state.templates[0].id.clone()]);
}

#[test]
fn unfinished_overwrite_recovers_and_blocks_a_second_import() {
    let source = Machine::new(ShellProfile::Zsh);
    let mut from = source.open();
    create(&mut from, "work", "value = 10");
    let file = source.package();
    export(&mut from, &file);
    let target = Machine::new(ShellProfile::Zsh);
    let mut to = target.open();
    let before = create(&mut to, "work", "value = 99");
    let preview = ready(to.prepare_import(&file, request(&to)));
    // 模拟文件已替换、数据库尚未提交时的中断，使用真实日志和重开入口恢复。
    let staged = to.preview.take().unwrap();
    let manifest = crate::history_store::encode(&staged.plan).unwrap();
    let pending = to.paths.data.join("pending.json");
    fs::write(&pending, manifest).unwrap();
    fs::write(&preview.files[0].path, "value = 10").unwrap();
    drop(to);
    let mut to = target.open();
    assert!(to.bootstrap().unwrap().pending_recovery);
    assert!(to.prepare_import(&file, request(&to)).is_err());
    assert!(to.export_bundle(&target.package(), request(&to)).is_err());
    let recovered = to.recover().unwrap();
    assert_eq!(recovered.state.revision, before.state.revision);
    assert_eq!(fs::read_to_string(&preview.files[0].path).unwrap(), "value = 99");
    assert!(!pending.exists());
    let preview = ready(to.prepare_import(&file, request(&to)));
    to.commit(&preview.id).unwrap();
    unchanged(&mut to, &file);
}

#[cfg(windows)]
#[test]
fn native_mac_aliases_and_manual_files_map_to_distinct_powershell_entries() {
    let source = Machine::new(ShellProfile::Zsh);
    let mut from = source.open();
    create(&mut from, "work", "active = true");
    // 纯手动记录既可能符合命令规则，也可能因文件名含空格而只能由面板管理。
    for name in ["settings.manual.json", "settings.手动 登记.json"] {
        let manual = from.paths.claude_root.join(name);
        fs::write(&manual, "{}").unwrap();
        apply(&mut from, json!({"type":"importConfig","kind":"claude","path":manual}));
    }
    let file = source.package();
    export(&mut from, &file);
    let target = Machine::new(ShellProfile::PowerShell);
    let mut to = target.open();
    for existing in ["function codex-work {}", "function global:codex-work {}",
        "Set-Alias -Name codex-work -Value Get-Date", "New-Alias -Value Get-Date -Name codex-work",
        "Set-Alias -Scope Global codex-work Get-Date", "New-Alias -Name:codex-work -Value Get-Date"] {
        fs::write(&to.paths.profile, existing).unwrap();
        assert!(to.prepare_import(&file, request(&to)).is_err());
        assert!(to.store.load().unwrap().imports.is_empty());
    }
    fs::write(&to.paths.profile, "# 本机\n").unwrap();
    let preview = ready(to.prepare_import(&file, request(&to)));
    assert_eq!(preview.transfer.as_ref().unwrap().source, "macOS");
    let after = to.commit(&preview.id).unwrap().snapshot.unwrap();
    let shell = fs::read_to_string(&to.paths.profile).unwrap();
    assert!(shell.contains("Register-CodexCommand codex-work"));
    assert!(!shell.contains("claude-manual"));
    assert_eq!(after.state.imports.len(), 2);
    assert!(after.state.imports.iter().all(|item| item.kind == Kind::Claude));
    export(&mut to, &target.package());
    unchanged(&mut from, &target.package());
}
