use super::{package::{platform, PortableBinding, PortableConfig, TransferData}, MAX_BUNDLE_BYTES};
use crate::{discovery, files, model::*};
use std::{collections::{HashMap, HashSet}, io::Write, path::Path};

pub(super) fn snapshot(
    paths: &Paths, state: &PanelState, inventory: Inventory, preferences: PanelPreferences,
) -> Result<(TransferData, Vec<FileGuard>)> {
    let mut bindings = HashMap::new();
    for binding in &state.bindings {
        if bindings.insert(binding.config_id.as_str(), binding).is_some() {
            return Err("同一配置有重复绑定，请检查后重新导出。".into());
        }
    }
    let mut registrations = HashMap::new();
    for record in &state.imports {
        let path = discovery::managed_path(paths, Path::new(&record.path), record.kind)?;
        let id = discovery::key(&path);
        if registrations.insert(id, record).is_some() {
            return Err(format!("配置重复登记：{}", record.path));
        }
    }
    let mut entries = inventory.configs;
    let rank = order(&state.config_order)?;
    entries.sort_by_key(|c| rank.get(c.id.as_str()).copied().unwrap_or(usize::MAX));
    let mut configs = Vec::with_capacity(entries.len());
    let mut filenames = HashMap::new();
    let mut guards = Vec::with_capacity(entries.len());
    let mut size = 0u64;
    for entry in entries {
        if let Some(error) = entry.error { return Err(format!("无法完整导出 {}：{error}", entry.path)); }
        let path = discovery::managed_path(paths, Path::new(&entry.path), entry.kind)?;
        let filename = path.file_name().and_then(|name| name.to_str()).ok_or("配置文件名无效。")?.to_owned();
        let (raw, identity) = files::read(&path)?.ok_or_else(|| format!("配置文件不存在：{filename}"))?;
        size += raw.len() as u64;
        if size > MAX_BUNDLE_BYTES { return Err("配置文件总大小超过 256 MiB。".into()); }
        if entry.hash.as_deref() != Some(files::hash(&raw).as_str()) || discovery::key(&path) != entry.id {
            return Err(format!("读取时配置已变化：{filename}，请刷新后重试。"));
        }
        let content = String::from_utf8(raw).map_err(|_| format!("配置不是有效的 UTF-8：{filename}"))?;
        let record = registrations.remove(&entry.id);
        let registration = if paths.shell_profile == ShellProfile::Zsh && entry.aliases.is_empty() {
            // 原有 Windows 入口优先；macOS 新建的配置按文件名生成命令。
            record.and_then(|record| record.windows.clone()).unwrap_or_else(|| WindowsRegistration {
                manual: entry.cli_auto_command.is_none(), aliases: entry.cli_auto_command.into_iter().collect(),
            })
        } else { WindowsRegistration { manual: record.is_some(), aliases: entry.aliases } };
        let binding = bindings.remove(entry.id.as_str()).map(PortableBinding::from);
        guards.push(FileGuard { path, hash: entry.hash, identity: Some(identity) });
        filenames.insert(entry.id, filename.clone());
        configs.push(PortableConfig { kind: entry.kind, filename, content, registration, binding });
    }
    if let Some(binding) = bindings.values().next() {
        let file = binding.config_path.as_deref().unwrap_or(&binding.config_id);
        return Err(format!("绑定失去配置入口，请先恢复文件登记或移除此绑定：{file}"));
    }
    if !registrations.is_empty() || state.config_order.iter().any(|id| !filenames.contains_key(id)) {
        return Err("登记记录或排序存在失效的配置引用，请先刷新并修复清单。".into());
    }
    let groups = state.config_groups.iter().map(|group| {
        let config_ids = group.config_ids.iter().map(|id| filenames.get(id).cloned()
            .ok_or_else(|| format!("分组「{}」中存在失效的配置引用。", group.name))).collect::<Result<_>>()?;
        Ok(ConfigGroup { config_ids, ..group.clone() })
    }).collect::<Result<_>>()?;
    let mut templates = state.templates.clone();
    let template_rank = order(&state.template_order)?;
    let ids: HashSet<_> = templates.iter().map(|t| t.id.as_str()).collect();
    if state.template_order.iter().any(|id| !ids.contains(id.as_str())) {
        return Err("通用配置排序包含失效引用，请刷新后重试。".into());
    }
    templates.sort_by_key(|t| template_rank.get(t.id.as_str()).copied().unwrap_or(usize::MAX));
    let data = TransferData {
        source: platform(paths.shell_profile)?.into(),
        created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        preferences, configs, templates, groups,
    };
    Ok((data, guards))
}

fn order(ids: &[String]) -> Result<HashMap<&str, usize>> {
    let rank: HashMap<_, _> = ids.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
    if rank.len() != ids.len() { return Err("排序中存在重复引用，请检查后重新导出。".into()); }
    Ok(rank)
}

fn destination(path: &Path) -> Result<Option<(String, String)>> {
    Ok(files::read_limited(path, MAX_BUNDLE_BYTES)?.map(|(bytes, identity)| (files::hash(&bytes), identity)))
}

// 先在同一目录独占创建临时文件，写入和最终复核均成功后才替换用户选择的包。
pub(super) fn publish(path: &Path, bytes: &[u8], verify: impl FnOnce() -> Result<()>) -> Result<()> {
    let expected = destination(path)?;
    let directory = path.parent().ok_or("无法确定迁移包保存目录。")?;
    let mut temp = tempfile::NamedTempFile::new_in(directory)
        .map_err(|e| format!("无法创建迁移包临时文件：{e}"))?;
    temp.write_all(bytes).and_then(|_| temp.as_file().sync_all())
        .map_err(|e| format!("写入迁移包失败：{e}"))?;
    verify()?;
    if destination(path)? != expected { return Err("迁移包保存目标已发生变化，请重新选择。".into()); }
    let result = if expected.is_some() { temp.persist(path) } else { temp.persist_noclobber(path) };
    result.map_err(|e| format!("保存迁移包失败：{}", e.error))?;
    Ok(())
}
