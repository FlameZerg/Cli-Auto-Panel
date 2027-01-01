use crate::{
    config_groups, discovery, files::{self, Text},
    model::{Alias, ApplyPlan, AstResult, ConfigEntry, ImportedConfig, Inventory, Kind, Paths, Result, ShellProfile, WindowsRegistration},
    profile_editor,
};
use std::path::Path;

// 只修改计划已捕获的 profile，防止在 macOS 上意外新建 .zshrc。
pub fn plan_profile(paths: &Paths, plan: &mut ApplyPlan, updated: &str) -> Result<()> {
    let change = plan.files.iter_mut().find(|file| file.path == paths.profile)
        .ok_or("操作计划缺少 shell profile 快照，请刷新清单。")?;
    let original = files::unpack(change.before.as_deref().ok_or("shell profile 已不存在。")?)?;
    let text = Text::decode(&original, paths.shell_profile == ShellProfile::PowerShell)?;
    change.after = Some(files::pack(&text.encode_exact(updated)));
    Ok(())
}

// 按 cli-auto 的安装器规则检查新文件名，旧文件仍允许读取和修正。
pub(crate) fn validate_source_name(paths: &Paths, ast: &AstResult, kind: Kind, name: &str) -> Result<()> {
    profile_editor::validate_name(name)?;
    if name.eq_ignore_ascii_case("auto") {
        return Err("auto 名称属于现有启动器管理入口，不能覆盖。".into());
    }
    if paths.shell_profile == ShellProfile::Zsh && zsh_source_command(ast, kind, name)?.is_none() {
        return Err("cli-auto 要求点和短横线分隔非空名称段，且不能使用保留名称或备份后缀。".into());
    }
    Ok(())
}

// 手动登记的文件可以没有启动器命令，已被其他入口占用的命令则始终拒绝。
pub(crate) fn zsh_source_command(ast: &AstResult, kind: Kind, name: &str) -> Result<Option<String>> {
    let Some(command) = discovery::cli_auto_command(kind, name) else { return Ok(None) };
    if ast.unmanaged_names.contains(&command) || ast.aliases.iter().any(|alias| alias.name == command) {
        return Err(format!("zsh 中已有同名命令，cli-auto 无法注册：{command}"));
    }
    Ok(Some(command))
}

// 旧函数是部分配置唯一的清单来源。移除前在同一事务中将其转成文件记录。
pub(crate) fn migrate_zsh_aliases(
    paths: &Paths, plan: &mut ApplyPlan, profile: &str, inventory: &Inventory,
) -> Result<()> {
    if paths.shell_profile != ShellProfile::Zsh {
        return Err("仅 macOS 支持迁移旧版 zsh 别名。".into());
    }
    let updated = crate::zsh_profile::without_legacy_aliases(profile)?;
    for entry in inventory.configs.iter().filter(|entry| !entry.aliases.is_empty()) {
        let imported = plan.after_state.imports.iter()
            .position(|item| item.kind == entry.kind && matches_path(&entry.id, Path::new(&item.path)));
        // 旧命令可能与文件名不同，先保留这些入口以便后续跨平台导出。
        let manual = imported.is_some();
        let windows = (manual || entry.aliases != entry.cli_auto_command.as_slice())
            .then(|| WindowsRegistration { manual, aliases: entry.aliases.clone() });
        let record = ImportedConfig { path: entry.path.clone(), kind: entry.kind, windows };
        if let Some(index) = imported { plan.after_state.imports[index] = record; }
        else { plan.after_state.imports.push(record); }
        if entry.error.is_some() || entry.cli_auto_command.is_none() {
            plan.notices.push(format!("请确认配置源可读、内容非空且文件名符合 cli-auto 规则后再注册命令：{}", entry.path));
        }
    }
    plan_profile(paths, plan, &updated)?;
    plan.label = "迁移旧版 zsh 别名".into();
    Ok(())
}

pub fn create(
    paths: &Paths, plan: &mut ApplyPlan, ast: &AstResult, profile_text: &str,
    kind: Kind, name: &str, content: &str,
) -> Result<std::path::PathBuf> {
    validate_source_name(paths, ast, kind, name)?;
    let (root, prefix) = match kind {
        Kind::Codex => (&paths.codex_root, "codex"),
        Kind::Claude => (&paths.claude_root, "claude"),
    };
    let logical_path = root.join(discovery::filename(kind, name));
    let path = discovery::managed_path(paths, &logical_path, kind)?;
    let primary = files::capture(&path, Some(content.as_bytes().to_vec()))?;
    if primary.before.is_some() {
        return Err("目标配置文件已经存在，不能通过新建入口覆盖。".into());
    }
    // macOS 以文件记录维持清单和绑定，事务提交后由 cli-auto 发布命令。
    if paths.shell_profile == ShellProfile::Zsh {
        plan.after_state.imports.push(ImportedConfig { path: path.to_string_lossy().into(), kind, windows: None });
        plan.files.push(primary);
        return Ok(path);
    }
    let command = format!("{prefix}-{name}");
    let updated = profile_editor::append(profile_text, ast,
        &[(command, logical_path.to_string_lossy().into(), kind)], paths.shell_profile)?;
    // 先发布配置，再注册入口，避免正常提交期间出现指向空文件的新命令。
    plan.files.push(primary);
    plan_profile(paths, plan, &updated)?;
    plan.files.sort_by_key(|f| f.path == paths.profile);
    Ok(path)
}

fn matches_path(id: &str, path: &Path) -> bool {
    discovery::key(path) == id || discovery::normalized(path)
        .is_ok_and(|resolved| discovery::key(&resolved) == id)
}

// 迁入新文件时也要检查面板外预先指向目标路径的命令。
pub(crate) fn has_unmanaged_reference(ast: &AstResult, id: &str) -> bool {
    ast.unmanaged_paths.iter().any(|path| matches_path(id, Path::new(path)))
}

pub(crate) fn ensure_unmanaged_paths_clear(ast: &AstResult, entry: &ConfigEntry) -> Result<()> {
    if has_unmanaged_reference(ast, &entry.id) {
        return Err(format!("{} 仍有面板外的 shell profile 引用，请先处理该引用。", entry.path));
    }
    Ok(())
}

// 依据本轮清单识别入口，其他条目的无效路径不会中断当前操作。
pub(crate) fn references(ast: &AstResult, entry: &ConfigEntry) -> Vec<Alias> {
    ast.aliases.iter().filter(|alias| entry.aliases.contains(&alias.name)
        && matches_path(&entry.id, Path::new(&alias.path))).cloned().collect()
}

pub fn delete_config(
    paths: &Paths, plan: &mut ApplyPlan, ast: &AstResult, profile_text: &str,
    entry: &ConfigEntry, expected_hash: &str,
) -> Result<()> {
    if entry.error.is_some() {
        return Err("配置文件有路径、身份或读取错误，请使用移除管理记录。".into());
    }
    ensure_unmanaged_paths_clear(ast, entry)?;
    let path = discovery::managed_path(paths, Path::new(&entry.path), entry.kind)?;
    let change = files::capture(&path, None)?;
    let before = change.before.as_deref().ok_or("配置文件已经不存在。")?;
    if files::hash(&files::unpack(before)?) != expected_hash {
        return Err("配置已被外部修改，请刷新清单并打开配置后再决定是否删除。".into());
    }
    // 即使是手工导入文件，也不在存在未知动态引用时贸然删除。
    profile_editor::editable(ast, profile_text, paths.shell_profile)?;
    let aliases = forget_config(paths, plan, ast, profile_text, entry)?;
    plan.files.push(change);
    if paths.shell_profile == ShellProfile::Zsh {
        plan.notices.push("将删除原路径中的配置源，使用该文件的 cli-auto 命令将无法继续启动。".into());
    } else {
        plan.notices.push(format!("原路径中的文件将真实删除，并移除 {} 个关联别名。备份可用于恢复。", aliases.len()));
    }
    Ok(())
}

pub(crate) fn forget_config(
    paths: &Paths, plan: &mut ApplyPlan, ast: &AstResult, profile_text: &str, entry: &ConfigEntry,
) -> Result<Vec<Alias>> {
    let aliases = references(ast, entry);
    if !aliases.is_empty() {
        let updated = profile_editor::remove(profile_text, ast, &aliases, paths.shell_profile)?;
        plan_profile(paths, plan, &updated)?;
    }
    // 移除管理记录无需读写源文件，缺失文件或无效导入路径也可清理。
    plan.after_state.bindings.retain(|b| b.config_id != entry.id);
    plan.after_state.imports.retain(|i| !matches_path(&entry.id, Path::new(&i.path)));
    // 真实删除时同步清理组成员；只移除别名入口时仍保留文件的分组关系。
    plan.after_state.config_groups = config_groups::rekey(&plan.after_state, &entry.id, None);
    plan.after_state.config_order = plan.after_state.config_order.iter()
        .filter(|id| *id != &entry.id).cloned().collect();
    plan.identity_changes.push(crate::model::ConfigIdentityChange {
        before: Some(entry.id.clone()), after: None,
    });
    Ok(aliases)
}

pub fn remove_alias(
    paths: &Paths, plan: &mut ApplyPlan, ast: &AstResult, profile_text: &str,
    entry: &ConfigEntry, name: &str,
) -> Result<()> {
    let alias = ast.aliases.iter().find(|a| a.name == name).ok_or("别名不存在。")?;
    let updated = profile_editor::remove(profile_text, ast, std::slice::from_ref(alias), paths.shell_profile)?;
    plan_profile(paths, plan, &updated)?;
    if entry.aliases.len() == 1 && entry.hash.is_some() {
        if !plan.after_state.imports.iter().any(|i| i.path == entry.path) {
            plan.after_state.imports.push(ImportedConfig {
                path: entry.path.clone(), kind: entry.kind, windows: None,
            });
        }
    } else if entry.aliases.len() == 1 && entry.hash.is_none() {
        plan.after_state.bindings.retain(|b| b.config_id != entry.id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::{Bootstrap, ChangeRequest, Preparation, Preview}, repository::Store, zsh_profile, Engine};
    use serde_json::{json, Value};
    use std::{fs, path::PathBuf};

    // 用临时目录走实际预览、提交和恢复入口，避免访问用户的 shell 及配置。
    struct Sandbox(PathBuf);

    impl Sandbox {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("panel-zsh-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&root).unwrap();
            fs::create_dir(root.join(".codex")).unwrap();
            fs::create_dir(root.join(".claude")).unwrap();
            Self(root)
        }

        fn open(&self) -> Engine {
            let paths = Paths {
                profile: self.0.join(".zshrc"), shell_profile: ShellProfile::Zsh,
                codex_root: self.0.join(".codex"), claude_root: self.0.join(".claude"),
                codex_base: self.0.join(".codex/config.toml"), data: self.0.join("data"),
            };
            Engine {
                store: Store::open(&paths.data).unwrap(), paths, ast_cache: None,
                historical_paths: None, read_targets: Default::default(), preview: None,
            }
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) { fs::remove_dir_all(&self.0).unwrap(); }
    }

    fn prepare(engine: &mut Engine, change: Value) -> Preview {
        let state = engine.store.load().unwrap();
        let request = ChangeRequest {
            expected_revision: state.revision, expected_layout_revision: state.layout_revision,
            change: serde_json::from_value(change).unwrap(),
        };
        match engine.prepare(request).unwrap() {
            Preparation::Ready(preview) => preview,
            Preparation::Unchanged { .. } => panic!("预期生成变更计划"),
        }
    }

    fn apply(engine: &mut Engine, change: Value) -> Bootstrap {
        let preview = prepare(engine, change);
        engine.commit(&preview.id).unwrap().snapshot.unwrap()
    }

    #[test]
    fn zsh_registration_failure_preserves_commit_and_can_be_retried() {
        let sandbox = Sandbox::new();
        let mut engine = sandbox.open();
        let preview = prepare(&mut engine, json!({
            "type":"createAlias", "kind":"claude", "name":"work", "content":"{}",
        }));
        let first = engine.commit(&preview.id).unwrap();
        assert!(first.warnings.iter().any(|warning| warning.contains("配置已保存") && warning.contains("install-macos")));
        assert_eq!(fs::read_to_string(engine.paths.claude_root.join("settings.work.json")).unwrap(), "{}");
        let saved = first.snapshot.unwrap();
        assert!(!saved.pending_recovery);
        assert_eq!(saved.inventory.configs[0].cli_auto_command.as_deref(), Some("claude-work"));
        let retry = engine.commit(&preview.id).unwrap();
        assert_eq!(retry.snapshot.unwrap().state.revision, saved.state.revision);
        assert_eq!(retry.warnings, first.warnings);
        assert!(engine.bootstrap().unwrap().inventory.warnings.is_empty());
        assert!(engine.refresh().unwrap().inventory.warnings.iter().any(|w| w.message.contains("命令注册")));
        assert!(!engine.paths.profile.exists());
    }

    #[test]
    fn zsh_import_and_body_edits_register_but_metadata_does_not() {
        let sandbox = Sandbox::new();
        let mut engine = sandbox.open();
        let path = engine.paths.claude_root.join("settings.work.json");
        fs::write(&path, "{}").unwrap();
        let import = prepare(&mut engine, json!({"type":"importConfig", "kind":"claude", "path":path}));
        let imported = engine.commit(&import.id).unwrap();
        assert!(imported.warnings.iter().any(|w| w.contains("命令注册")));
        let config = &imported.snapshot.unwrap().inventory.configs[0];
        let save = prepare(&mut engine, json!({
            "type":"saveConfig", "id":config.id, "content":"{\"model\":\"work\"}", "expectedHash":config.hash,
        }));
        assert!(engine.commit(&save.id).unwrap().warnings.iter().any(|w| w.contains("命令注册")));
        let forget = prepare(&mut engine, json!({"type":"forgetConfig", "id":config.id}));
        assert!(engine.commit(&forget.id).unwrap().warnings.is_empty());
        assert!(path.exists());
    }

    #[test]
    fn zsh_sources_survive_reopen_and_rename_without_registering_functions() {
        let sandbox = Sandbox::new();
        let mut engine = sandbox.open();
        fs::write(&engine.paths.codex_base, "model = 'base'").unwrap();
        let content = "model = 'work'";
        let preview = prepare(&mut engine, json!({
            "type":"createAlias", "kind":"codex", "name":"work", "content":content,
        }));
        assert_eq!(preview.files.len(), 1);
        assert_eq!(preview.files[0].after, content);
        fs::write(&engine.paths.codex_base, "model = 'changed'").unwrap();
        engine.commit(&preview.id).unwrap();
        drop(engine);
        let mut engine = sandbox.open();
        let created = engine.bootstrap().unwrap();
        let entry = &created.inventory.configs[0];
        assert!(entry.aliases.is_empty());
        assert_eq!(entry.cli_auto_command.as_deref(), Some("codex-work"));
        let renamed = apply(&mut engine, json!({
            "type":"saveConfig", "id":entry.id, "name":"work-dev", "content":content, "expectedHash":entry.hash,
        }));
        let target = &renamed.inventory.configs[0];
        assert_eq!(target.cli_auto_command.as_deref(), Some("codex-work-dev"));
        let deleted = apply(&mut engine, json!({
            "type":"deleteConfig", "id":target.id, "expectedHash":target.hash,
        }));
        assert!(deleted.inventory.configs.is_empty());
        assert!(!engine.paths.profile.exists());
        assert_eq!(fs::read_to_string(&engine.paths.codex_base).unwrap(), "model = 'changed'");
    }

    #[test]
    fn migration_is_previewed_and_reversible_without_losing_the_source() {
        let sandbox = Sandbox::new();
        let mut engine = sandbox.open();
        let source = engine.paths.claude_root.join("settings.work.json");
        fs::write(&source, "{}").unwrap();
        let user = "alias ll='ls -l'\n";
        let block = zsh_profile::legacy_entry("claude-work", source.to_str().unwrap(), Kind::Claude);
        let original = format!("{user}{block}");
        fs::write(&engine.paths.profile, &original).unwrap();
        let preview = prepare(&mut engine, json!({"type":"migrateZshAliases"}));
        assert_eq!(preview.files.len(), 1);
        assert_eq!(preview.files[0].after, user);
        assert_eq!(fs::read_to_string(&engine.paths.profile).unwrap(), original);
        let migrated = engine.commit(&preview.id).unwrap().snapshot.unwrap();
        assert_eq!(migrated.legacy_zsh_alias_count, 0);
        assert_eq!(migrated.state.imports.len(), 1);
        assert_eq!(migrated.inventory.configs[0].cli_auto_command.as_deref(), Some("claude-work"));
        let restored = apply(&mut engine, json!({"type":"restoreBackup", "id":preview.id}));
        assert_eq!(restored.legacy_zsh_alias_count, 1);
        assert!(restored.state.imports.is_empty());
        assert_eq!(fs::read_to_string(&engine.paths.profile).unwrap(), original);
        assert_eq!(fs::read_to_string(source).unwrap(), "{}");
    }
}
