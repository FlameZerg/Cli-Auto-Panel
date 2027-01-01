use super::{metadata, package::{name_key, PortableConfig, TransferData}};
use crate::{alias_service, compatibility, discovery, files, model::*, profile_editor};
use std::{collections::{HashMap, HashSet}, fs, path::Path};

pub(super) struct Target {
    pub id: String,
    pub path: String,
}

fn root(paths: &Paths, kind: Kind) -> &Path {
    match kind { Kind::Codex => &paths.codex_root, Kind::Claude => &paths.claude_root }
}

// 目标目录还可能有面板外文件。即便当前卷区分大小写，也要拦截换机后会合并的名称。
pub(crate) fn check_names(paths: &Paths, plan: &ApplyPlan) -> Result<()> {
    for kind in [Kind::Codex, Kind::Claude] {
        let names: HashMap<_, _> = plan.files.iter().map(|change| &change.path)
            .chain(plan.guards.iter().map(|guard| &guard.path))
            .filter_map(|path| path.file_name()?.to_str())
            .filter(|name| discovery::suffix(kind, name).is_some())
            .map(|name| (name_key(name), name)).collect();
        if names.is_empty() { continue; }
        let directory = root(paths, kind);
        let entries = fs::read_dir(directory).map_err(|e| format!("目标目录不可用 {}：{e}", directory.display()))?;
        for entry in entries {
            let filename = entry.map_err(|e| format!("无法检查目标目录：{e}"))?.file_name();
            let Some(name) = filename.to_str() else { continue };
            if let Some(expected) = names.get(&name_key(name)) {
                if name != *expected {
                    return Err(format!("目标文件存在大小写或 Unicode 名称冲突：{name} / {expected}"));
                }
            }
        }
    }
    Ok(())
}

fn capture(
    paths: &Paths, config: &PortableConfig, local: &HashMap<&str, &ConfigEntry>, ast: &AstResult,
) -> Result<(Target, FileChange)> {
    let logical = root(paths, config.kind).join(&config.filename);
    let path = discovery::managed_path(paths, &logical, config.kind)?;
    let id = discovery::key(&path);
    let file = files::capture(&path, Some(config.content.as_bytes().to_vec()))?;
    if let Some(entry) = local.get(id.as_str()) {
        if let Some(error) = &entry.error { return Err(error.clone()); }
        let bytes = files::unpack(file.before.as_deref().ok_or("本机文件已被移除。")?)?;
        if entry.kind != config.kind || entry.hash.as_deref() != Some(files::hash(&bytes).as_str()) {
            return Err("本机文件在准备过程中发生变化，请刷新清单。".into());
        }
    } else if file.before.is_some() {
        return Err("存在面板未管理的同名文件，请先登记或移走该文件。".into());
    }
    if file.before != file.after && alias_service::has_unmanaged_reference(ast, &id) {
        return Err("目标文件仍有面板外的 shell 引用，请先核对。".into());
    }
    let path = path.to_str().ok_or("本机配置路径不是有效的 Unicode 文本。")?.to_owned();
    Ok((Target { id, path }, file))
}

fn windows_commands(
    paths: &Paths, config: &PortableConfig, target: &Target, commands: &HashMap<String, (&str, &str)>,
    additions: &mut Vec<(String, String, Kind)>,
) -> Result<()> {
    let logical = root(paths, config.kind).join(&config.filename);
    let path = logical.to_str().ok_or("命令路径不是有效的 Unicode 文本。")?;
    if path.chars().any(char::is_control) { return Err("命令路径包含控制字符。".into()); }
    for alias in &config.registration.aliases {
        match commands.get(&name_key(alias)) {
            Some((name, id)) if *name == alias && *id == target.id => continue,
            Some(_) => return Err(format!("本机已有同名的 Windows 命令：{alias}")),
            None if paths.shell_profile == ShellProfile::PowerShell =>
                additions.push((alias.clone(), path.into(), config.kind)),
            None => {}
        }
    }
    Ok(())
}

// macOS 上的 Windows 命令可能只在登记记录中。合并前也需检查这些名称，确保还能迁回。
fn command_index<'a>(
    paths: &Paths, inventory: &'a Inventory, ast: &'a AstResult, imports: &'a [ImportedConfig],
    records: &HashMap<String, usize>,
) -> HashMap<String, (&'a str, &'a str)> {
    let mut commands = HashMap::new();
    for entry in &inventory.configs {
        let names = if paths.shell_profile == ShellProfile::Zsh && entry.aliases.is_empty() {
            records.get(&entry.id).and_then(|index| imports[*index].windows.as_ref())
                .map_or(entry.cli_auto_command.as_slice(), |registration| registration.aliases.as_slice())
        } else { &entry.aliases };
        for name in names {
            commands.insert(name_key(name), (name.as_str(), entry.id.as_str()));
        }
    }
    if paths.shell_profile == ShellProfile::PowerShell {
        for name in &ast.unmanaged_names { commands.insert(name_key(name), (name.as_str(), "")); }
    }
    commands
}

fn registration(
    paths: &Paths, ast: &AstResult, config: &PortableConfig, target: &Target,
    previous: Option<&ImportedConfig>, notices: &mut Vec<String>,
) -> Result<Option<ImportedConfig>> {
    let incoming = &config.registration;
    let windows = if paths.shell_profile == ShellProfile::Zsh {
        let suffix = config.suffix()?;
        let mut merged = incoming.clone();
        // 已在本机保存的额外入口也要保留，防止跨机合并丢失别名。
        if let Some(old) = previous.and_then(|record| record.windows.as_ref()) {
            let names: HashSet<_> = incoming.aliases.iter().map(|name| name_key(name)).collect();
            merged.aliases.extend(old.aliases.iter().filter(|name| !names.contains(&name_key(name))).cloned());
            merged.manual |= old.manual;
        }
        // 单文件入口允许手动登记含空格等无法生成命令的文件，整包往返也应保留该记录。
        if !merged.aliases.is_empty() { profile_editor::validate_name(suffix)?; }
        let command = alias_service::zsh_source_command(ast, config.kind, suffix)?;
        if let Some(command) = command.filter(|_| !config.text().is_empty()) {
            if merged.aliases.iter().any(|name| name != &command) {
                notices.push(format!("{} 在 macOS 使用 {command}。原 Windows 命令随包保留：{}",
                    config.filename, merged.aliases.join("、")));
            }
            (merged.manual || merged.aliases != [command.as_str()]).then_some(merged)
        } else if merged.manual && merged.aliases.is_empty() {
            notices.push(format!("{} 仅手动登记，cli-auto 无法为此文件生成命令。", config.filename));
            Some(merged)
        } else {
            return Err("cli-auto 要求配置内容非空，文件名符合命令注册规则。".into());
        }
    } else if incoming.manual && previous.is_none() { None } else { return Ok(None) };
    Ok(Some(ImportedConfig { kind: config.kind, path: target.path.clone(), windows }))
}

fn check_portability(label: &str, content: &str, notices: &mut Vec<String>) {
    // 只提示位置，保留用户原文，避免将路径、脚本参数和密钥写进提示或日志。
    let bytes = content.as_bytes();
    let drive = bytes.windows(3).enumerate().any(|(i, s)| s[0].is_ascii_alphabetic() && s[1] == b':'
        && matches!(s[2], b'\\' | b'/') && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()));
    if drive || ["/Users/", "/Volumes/", "/opt/", "/usr/local/", "mcpServers", "mcp_servers",
        ".ps1", ".cmd", ".bat", ".sh", ".zsh", "%USERPROFILE%", "$HOME/"].iter().any(|part| content.contains(part)) {
        notices.push(format!("「{label}」含本机路径、脚本或 MCP 配置，迁入后请核对目标机环境。"));
    }
}

pub(super) fn prepare(
    paths: &Paths, plan: &mut ApplyPlan, ast: &AstResult, profile: &str, inventory: &Inventory,
    data: TransferData, preferences: PanelPreferences,
) -> Result<ImportSummary> {
    let local: HashMap<_, _> = inventory.configs.iter().map(|c| (c.id.as_str(), c)).collect();
    let bound: HashSet<_> = plan.before_state.bindings.iter().map(|b| b.config_id.as_str()).collect();
    let mut records = HashMap::new();
    for (index, record) in plan.before_state.imports.iter().enumerate() {
        if let Ok(path) = discovery::managed_path(paths, Path::new(&record.path), record.kind) {
            if records.insert(discovery::key(&path), index).is_some() {
                return Err(format!("本机配置存在重复登记：{}", record.path));
            }
        }
    }
    let commands = command_index(paths, inventory, ast, &plan.before_state.imports, &records);
    let mut targets = Vec::new();
    let mut additions = Vec::new();
    let mut added = 0;
    let mut updated = 0;
    let mut conflicts = Vec::new();
    for config in &data.configs {
        let resolved = capture(paths, config, &local, ast).and_then(|(target, file)| {
            if !local.contains_key(target.id.as_str()) && bound.contains(target.id.as_str()) {
                return Err("目标仍有失效绑定，请先核对该绑定。".into());
            }
            windows_commands(paths, config, &target, &commands, &mut additions)?;
            let previous = records.get(&target.id).map(|index| &plan.before_state.imports[*index]);
            let record = registration(paths, ast, config, &target, previous, &mut plan.notices)?;
            Ok((target, file, record))
        });
        let (target, file, record) = match resolved {
            Ok(result) => result,
            Err(error) => { conflicts.push(format!("{}：{error}", config.filename)); continue; }
        };
        if let Some(record) = record {
            if let Some(index) = records.get(&target.id) { plan.after_state.imports[*index] = record; }
            else { plan.after_state.imports.push(record); }
        }
        if file.before.is_none() { added += 1; }
        else if file.before != file.after { updated += 1; }
        check_portability(&config.filename, config.text(), &mut plan.notices);
        targets.push(target);
        plan.files.push(file);
    }
    if !conflicts.is_empty() { return Err(conflicts.join("\n")); }
    if !additions.is_empty() {
        if !plan.files.iter().any(|f| f.path == paths.profile) {
            return Err(format!("缺少注册命令所需的 PowerShell profile：{}", paths.profile.display()));
        }
        let updated = profile_editor::append(profile, ast, &additions, paths.shell_profile)?;
        alias_service::plan_profile(paths, plan, &updated)?;
        if additions.iter().any(|(_, _, kind)| *kind == Kind::Codex) {
            plan.notices.push("Codex 命令登记依赖本机的 Register-CodexCommand 启动器。请在新开的 PowerShell 中核对命令。".into());
        }
        // 先发布全部配置源，最后一次性登记 PowerShell 命令。
        plan.files.sort_by_key(|file| file.path == paths.profile);
    }
    if paths.shell_profile == ShellProfile::PowerShell && data.configs.iter().any(|c| c.kind == Kind::Codex) {
        if let Some(guard) = compatibility::inspect_codex(paths)? { plan.files.push(guard); }
    }
    for template in &data.templates { check_portability(&template.name, &template.content, &mut plan.notices); }
    metadata::merge(plan, &data, &targets, inventory, preferences)?;
    plan.label = "导入全部数据".into();
    Ok(ImportSummary {
        source: data.source, created_at: data.created_at, added, updated,
        reused: targets.len() - added - updated, templates: data.templates.len(), groups: data.groups.len(),
        bindings: data.configs.iter().filter(|config| config.binding.is_some()).count(),
        preferences: data.preferences,
    })
}
