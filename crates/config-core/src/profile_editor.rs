use crate::{
    files::{self, Text},
    model::{Alias, AstResult, Kind, Result, ShellProfile},
};
use std::path::Path;

const BEGIN: &str = "# >>> CLI 通用配置面板管理的别名";
const END: &str = "# <<< CLI 通用配置面板管理的别名";

pub fn parse(text: &str, shell: ShellProfile) -> Result<AstResult> {
    match shell {
        ShellProfile::PowerShell => {
            #[cfg(windows)]
            {
                let result = crate::powershell::helper(&serde_json::json!({ "action": "parse", "text": text }))
                    .map_err(|e| format!("无法解析 profile 语法结构：{e}"))?;
                serde_json::from_value(result).map_err(|error| format!("profile 语法结构解析失败：{error}"))
            }
            #[cfg(not(windows))]
            { Err("PowerShell profile 仅支持 Windows。".into()) }
        }
        ShellProfile::Zsh => crate::zsh_profile::parse(text),
        ShellProfile::Unsupported => Err("当前系统暂不支持 shell profile 别名管理。".into()),
    }
}

pub fn read(path: &Path, shell: ShellProfile) -> Result<(Text, Vec<u8>, Option<String>)> {
    let (bytes, identity) = match files::read(path)? {
        Some((bytes, identity)) => (bytes, Some(identity)),
        None if shell == ShellProfile::Zsh => (Vec::new(), None),
        None => return Err("指定的 PowerShell profile 不存在。".into()),
    };
    let text = Text::decode(&bytes, shell == ShellProfile::PowerShell)?;
    Ok((text, bytes, identity))
}

// 语法错误（errors）只做位置标记，不再整体阻断 profile 修改：损坏行之外的
// 注册、别名与文件操作照常可用（对齐 cc-switch 的"标记不阻断"策略）。
// 仅当存在无法安全确定编辑范围的警告（动态注册、重复别名）时才保持快速失败。
pub fn editable_kind(ast: &AstResult) -> Result<()> {
    if !ast.warnings.is_empty() {
        return Err("profile 存在动态注册或重复别名，已阻止自动修改；请先手动处理。".into());
    }
    Ok(())
}

pub fn editable(ast: &AstResult, text: &str, shell: ShellProfile) -> Result<()> {
    editable_kind(ast)?;
    if shell == ShellProfile::PowerShell && text.contains("# SIG # Begin signature block") {
        return Err("profile 带有数字签名，自动修改会破坏签名，已停止。".into());
    }
    Ok(())
}

pub fn validate_name(name: &str) -> Result<()> {
    // Codex 与 Claude 统一放行 Unicode 字母：中文别名从 AST 解析到注册生成全链路受支持。
    let valid = !name.is_empty()
        && name.len() <= 80
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains("..")
        && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !valid {
        return Err("名称须为 1～80 字节的字母（含中文）、数字、点、短横线或下划线，不允许连续点或首尾点。".into());
    }
    Ok(())
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

// 新建和原位改名共用同一种静态注册语法。
fn registration(name: &str, path: &str, kind: Kind) -> String {
    match kind {
        Kind::Codex => format!("Register-CodexCommand {name} {}", quote(path)),
        Kind::Claude => format!("function {name} {{ claude --settings {} @args }}", quote(path)),
    }
}

pub fn append(text: &str, ast: &AstResult, aliases: &[(String, String, Kind)], shell: ShellProfile) -> Result<String> {
    editable(ast, text, shell)?;
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    // macOS 的命令由 cli-auto 注册，面板不再生成同名 zsh 函数。
    if shell != ShellProfile::PowerShell {
        return Err("当前系统暂不支持 shell profile 别名管理。".into());
    }
    let mut lines = Vec::new();
    for (name, path, kind) in aliases {
        if ast.aliases.iter().any(|a| a.name.eq_ignore_ascii_case(name)) {
            return Err(format!("别名已存在，拒绝覆盖：{name}"));
        }
        lines.push(registration(name, path, *kind));
    }
    let block = format!("{}{newline}", lines.join(newline));
    let begin_count = text.matches(BEGIN).count();
    let end_count = text.matches(END).count();
    let updated = match (begin_count, end_count) {
        (0, 0) => format!("{text}{newline}{newline}{BEGIN}{newline}{block}{END}{newline}"),
        (1, 1) => {
            let start = text.find(BEGIN).ok_or("管理区域缺少开始标记。")?;
            let end = text.find(END).ok_or("管理区域缺少结束标记。")?;
            if start >= end || !text[..end].ends_with('\n') {
                return Err("profile 管理区域边界无效，请先手动检查。".into());
            }
            format!("{}{block}{}", &text[..end], &text[end..])
        }
        _ => return Err("profile 存在重复或不完整的管理区域标记。".into()),
    };
    let after = ensure_valid(&updated, shell)?;
    for (name, path, kind) in aliases {
        if !after.aliases.iter().any(|a| &a.name == name && &a.path == path && &a.kind == kind) {
            return Err("新注册未出现在顶层语法结构中，可能存在无效的管理标记，已停止。".into());
        }
    }
    for original in &ast.aliases {
        if after.errors.is_empty()
            && !after.aliases.iter().any(|a| a.name == original.name && a.path == original.path && a.kind == original.kind) {
            return Err("生成注册时影响了其他别名，已停止。".into());
        }
    }
    Ok(updated)
}

// PowerShell 的偏移为 UTF-16 码元；转换后再修改 Rust UTF-8 字符串，避免中文错位。
fn byte_offset(text: &str, offset: usize) -> Result<usize> {
    let mut units = 0;
    for (i, c) in text.char_indices() {
        if units == offset {
            return Ok(i);
        }
        units += c.len_utf16();
    }
    if units == offset { Ok(text.len()) } else { Err("profile 字符偏移不合法。".into()) }
}

// 由后向前替换原始 AST 范围，保留注册顺序、行尾注释和管理区域之外的文本。
fn rewrite_aliases<'a>(text: &str, replacements: impl Iterator<Item = (&'a Alias, String)>) -> Result<String> {
    let mut ranges: Vec<_> = replacements.map(|(alias, replacement)| {
        Ok((byte_offset(text, alias.start)?, byte_offset(text, alias.end)?, replacement))
    }).collect::<Result<_>>()?;
    ranges.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    let mut updated = text.to_owned();
    let mut last_start = text.len();
    for (start, end, replacement) in ranges {
        if start >= end || end > last_start {
            return Err("profile 注册范围无效或重叠，已停止修改。".into());
        }
        updated.replace_range(start..end, &replacement);
        last_start = start;
    }
    Ok(updated)
}

pub fn remove(text: &str, ast: &AstResult, aliases: &[Alias], shell: ShellProfile) -> Result<String> {
    if shell != ShellProfile::PowerShell {
        return Err("macOS 命令由 cli-auto 管理，请先预览迁移旧版面板别名。".into());
    }
    editable(ast, text, shell)?;
    let updated = rewrite_aliases(text, aliases.iter().map(|alias| (alias, String::new())))?;
    let after = ensure_valid(&updated, shell)?;
    // 语法错误标记不阻断（原始文本可能本就带错误行，删除后仍保留），仅在
    // 解析成功时才校验“删掉的别名确实从顶层消失了”。
    if after.errors.is_empty()
        && aliases.iter().any(|removed| after.aliases.iter().any(|a| a.name == removed.name)) {
        return Err("别名删除后仍存在对应顶层注册，已停止。".into());
    }
    Ok(updated)
}

// 共享配置仅改动文件名派生的命令，其他入口保留各自的名称并同步指向新文件。
pub fn relocate(
    text: &str, ast: &AstResult, aliases: &[Alias], original_name: &str, name: &str, target: &str, shell: ShellProfile,
) -> Result<String> {
    if aliases.is_empty() { return Ok(text.into()); }
    if shell != ShellProfile::PowerShell {
        return Err("macOS 命令由 cli-auto 管理，请先预览迁移旧版面板别名。".into());
    }
    let mut names: std::collections::HashSet<_> = ast.aliases.iter()
        .filter(|other| !aliases.iter().any(|alias| alias.start == other.start))
        .map(|other| &other.name).chain(&ast.unmanaged_names).map(|name| name.to_lowercase()).collect();
    let mut registrations = Vec::new();
    for alias in aliases {
        let (prefix, suffix) = alias.name.split_once('-').ok_or("命令名称缺少受支持的启动器前缀。")?;
        match (alias.kind, prefix.to_ascii_lowercase().as_str()) {
            (Kind::Codex, "codex") | (Kind::Claude, "claude") => {}
            _ => return Err("命令启动器与配置类型不匹配，已停止重命名。".into()),
        }
        let command = if aliases.len() == 1 || suffix.to_lowercase() == original_name.to_lowercase() {
            format!("{prefix}-{name}")
        } else {
            alias.name.clone()
        };
        if !names.insert(command.to_lowercase()) {
            return Err(format!("目标命令已经存在，拒绝覆盖：{command}"));
        }
        registrations.push((alias, command));
    }
    let updated = rewrite_aliases(text, registrations.iter().map(|(alias, command)| {
        (*alias, registration(command, target, alias.kind))
    }))?;
    // 只解析一次最终文本，逐条校验改名入口和其余注册，避免中间态解析误判。
    let after = ensure_valid(&updated, shell)?;
    let expected = ast.aliases.iter().map(|original| {
        match registrations.iter().find(|(alias, _)| alias.start == original.start) {
            Some((_, command)) => (command.as_str(), target, original.kind),
            None => (original.name.as_str(), original.path.as_str(), original.kind),
        }
    });
    let actual = after.aliases.iter().map(|alias| (alias.name.as_str(), alias.path.as_str(), alias.kind));
    if after.errors.len() > ast.errors.len() || !actual.eq(expected) {
        return Err("重命名后的 profile 注册与预期不一致，已停止写入。".into());
    }
    Ok(updated)
}

// 写入前的自检：语法错误沿用“标记不阻断”策略——只要本次编辑没有引入新错误即可落盘。
// warnings（动态注册/重复别名）出现即拒绝，这两类无法安全确定编辑范围。
fn ensure_valid(text: &str, shell: ShellProfile) -> Result<AstResult> {
    let result = parse(text, shell)?;
    if !result.warnings.is_empty() {
        return Err("更新后的 profile 含动态注册或重复别名，未写入文件。".into());
    }
    Ok(result)
}
