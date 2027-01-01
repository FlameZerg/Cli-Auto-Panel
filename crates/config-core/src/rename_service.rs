use crate::{
    alias_service, config_groups, discovery, files,
    model::{ApplyPlan, AstResult, ConfigEntry, ConfigIdentityChange, FileChange, ImportedConfig, Inventory, Kind, Paths, Result},
    profile_editor,
};
use std::path::Path;

pub(crate) fn relocate(
    paths: &Paths, plan: &mut ApplyPlan, ast: &AstResult, profile: &str, inventory: &Inventory,
    entry: &ConfigEntry, original_name: &str, name: &str,
) -> Result<()> {
    let source = discovery::managed_path(paths, Path::new(&entry.path), entry.kind)?;
    alias_service::validate_source_name(paths, ast, entry.kind, name)?;
    let filename = discovery::filename(entry.kind, name);
    // 与新建入口一致，给启动器写入配置根目录下的常规路径，文件事务使用规范化路径。
    let root = match entry.kind { Kind::Codex => &paths.codex_root, Kind::Claude => &paths.claude_root };
    let logical_path = root.join(&filename);
    let target = discovery::managed_path(paths, &logical_path, entry.kind)?;
    alias_service::ensure_unmanaged_paths_clear(ast, entry)?;
    let aliases = alias_service::references(ast, entry);
    profile_editor::editable(ast, profile, paths.shell_profile)?;
    let target_text = logical_path.to_str().ok_or("命令路径不是有效的 Unicode 文本。")?;
    let updated = profile_editor::relocate(profile, ast, &aliases, original_name, name, target_text, paths.shell_profile)?;
    if updated != profile { alias_service::plan_profile(paths, plan, &updated)?; }
    let (created, removed) = move_document(paths, plan, inventory, entry, &source, &target)?;
    let id = discovery::key(&target);
    plan.after_state.config_groups = config_groups::rekey(&plan.after_state, &entry.id, Some(&id));
    plan.after_state.config_order = plan.after_state.config_order.iter()
        .map(|current| if current == &entry.id { id.clone() } else { current.clone() }).collect();
    plan.identity_changes.push(ConfigIdentityChange { before: Some(entry.id.clone()), after: Some(id) });
    // 先发布目标文件，再切换命令，最后移除已被替代的文件。
    let mut remaining = std::mem::take(&mut plan.files);
    remaining.sort_by_key(|change| change.path == paths.profile);
    plan.files = std::iter::once(created).chain(remaining).chain(std::iter::once(removed)).collect();
    plan.label = format!("重命名配置为「{filename}」并保存");
    Ok(())
}

fn move_document(
    paths: &Paths, plan: &mut ApplyPlan, inventory: &Inventory, entry: &ConfigEntry, source: &Path, target: &Path,
) -> Result<(FileChange, FileChange)> {
    let id = discovery::key(target);
    if id == entry.id {
        return Err("当前文件系统无法区分这两个目标路径；请先改为其他名称，再改为目标名称。".into());
    }
    if inventory.configs.iter().any(|config| config.id == id)
        || plan.after_state.bindings.iter().any(|binding| binding.config_id == id) {
        return Err("目标路径已在管理清单中或有绑定，不能通过重命名覆盖。".into());
    }
    let index = plan.files.iter().position(|change| change.path == source)
        .ok_or("操作计划缺少待重命名的配置。")?;
    let saved = plan.files.remove(index);
    let output = files::unpack(saved.after.as_deref().ok_or("待重命名的配置结果缺失。")?)?;
    let created = files::capture(target, Some(output))?;
    if created.before.is_some() { return Err("目标配置文件已经存在，不能通过重命名覆盖。".into()); }
    plan.after_state.bindings = plan.after_state.bindings.iter().map(|binding| {
        if binding.config_id == entry.id {
            crate::model::Binding {
                config_id: id.clone(), config_path: Some(target.to_string_lossy().into()), ..binding.clone()
            }
        } else { binding.clone() }
    }).collect();
    for import in &mut plan.after_state.imports {
        if discovery::managed_path(paths, Path::new(&import.path), import.kind).is_ok_and(|path| path == source) {
            *import = renamed_import(import, source, target)?;
        }
    }
    Ok((created, FileChange { after: None, ..saved }))
}

// 迁入的备用名称随文件保留，只有原文件名派生的命令同步改名。
fn renamed_import(record: &ImportedConfig, source: &Path, target: &Path) -> Result<ImportedConfig> {
    let mut next = ImportedConfig { path: target.to_string_lossy().into(), ..record.clone() };
    let Some(registration) = &mut next.windows else { return Ok(next) };
    let command = |path: &Path| {
        let suffix = discovery::suffix(record.kind, path.file_name()?.to_str()?)?;
        discovery::cli_auto_command(record.kind, suffix)
    };
    let (Some(old), Some(new)) = (command(source), command(target)) else { return Ok(next) };
    let Some(index) = registration.aliases.iter().position(|alias| alias == &old) else { return Ok(next) };
    let normalized = new.to_lowercase();
    if registration.aliases.iter().any(|alias| alias != &old && alias.to_lowercase() == normalized) {
        return Err("重命名会与保留的 Windows 命令重名。".into());
    }
    registration.aliases[index] = new;
    Ok(next)
}
