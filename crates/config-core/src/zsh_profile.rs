use crate::{
    files,
    model::{Alias, AstResult, Kind, Result},
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::Deserialize;
#[cfg(target_os = "macos")]
use std::{io::Write, process::{Command, Stdio}};

const BEGIN: &str = "# >>> CLI AUTO PANEL MANAGED ZSH ALIASES";
const END: &str = "# <<< CLI AUTO PANEL MANAGED ZSH ALIASES";
const ENTRY_BEGIN: &str = "# >>> CLI-AUTO-PANEL-ALIAS-V1:";
const ENTRY_END: &str = "# <<< CLI-AUTO-PANEL-ALIAS-V1:";

#[derive(Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
struct ManagedAlias {
    name: String,
    path: String,
    kind: Kind,
}

struct ManagedBlock {
    start: usize,
    end: usize,
    entries: Vec<Alias>,
}

struct ShellWord {
    value: String,
    dynamic: bool,
    boundary_before: bool,
}

fn lines(text: &str) -> impl Iterator<Item = (usize, usize, &str)> {
    let mut offset = 0;
    text.split_inclusive('\n').map(move |line| {
        let start = offset;
        offset += line.len();
        let content = line.trim_end_matches('\n').trim_end_matches('\r');
        (start, offset, content)
    })
}

// 返回内容切片来自 line，因此返回生命周期只与 line 绑定。
fn marker_payload<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    line.strip_prefix(marker)
}

fn alias_from_payload(payload: &str) -> Result<ManagedAlias> {
    let bytes = URL_SAFE_NO_PAD.decode(payload).map_err(|_| "zsh profile 别名元数据编码无效。")?;
    serde_json::from_slice(&bytes).map_err(|_| "zsh profile 别名元数据结构无效。".into())
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn profile_name(name: &str) -> String {
    format!("cli-auto-panel-{}", &files::hash(name.as_bytes())[..32])
}

fn validate_command_name(name: &str, kind: Kind) -> Result<()> {
    let prefix = match kind { Kind::Codex => "codex-", Kind::Claude => "claude-" };
    let Some(suffix) = name.strip_prefix(prefix) else {
        return Err(format!("zsh 别名与配置类型不匹配：{name}"));
    };
    let valid = !suffix.is_empty() && !suffix.starts_with('.') && !suffix.ends_with('.')
        && !suffix.contains("..")
        && suffix.chars().all(|character| character.is_alphanumeric() || matches!(character, '-' | '_' | '.'));
    if !valid { return Err(format!("zsh 别名名称无效：{name}")); }
    Ok(())
}

// 仅用于逐字核验旧版 V1 函数的归属。新建、改名和启动均不再发布这段脚本。
fn legacy_function(alias: &ManagedAlias) -> Result<String> {
    validate_command_name(&alias.name, alias.kind)?;
    if alias.path.chars().any(|character| matches!(character, '\0' | '\r' | '\n')) {
        return Err("别名配置路径包含 zsh 不支持的控制字符。".into());
    }
    let source = shell_quote(&alias.path);
    let mut body = format!("function {}() {{\n", alias.name);
    body.push_str(&format!("  local _cap_source={source}\n"));
    body.push_str("  if [[ ! -f \"$_cap_source\" ]]; then\n");
    body.push_str(&format!("    print -u2 -- {}\n", shell_quote("别名配置文件不存在，请刷新面板后重试。")));
    body.push_str("    return 1\n  fi\n");
    body.push_str("  local -a _cap_paths=()\n  local _cap_entry\n  local _cap_cli=\"\"\n");
    body.push_str("  local _cap_shim=\"${HOME}/.local/share/cli-auto/macos-bin\"\n");
    body.push_str("  for _cap_entry in \"${path[@]}\"; do\n");
    body.push_str("    [[ -n \"$_cap_entry\" ]] || _cap_entry=\".\"\n");
    body.push_str("    [[ \"${_cap_entry:A}\" == \"${_cap_shim:A}\" ]] && continue\n");
    body.push_str("    _cap_paths+=(\"$_cap_entry\")\n");
    let executable = match alias.kind { Kind::Codex => "codex", Kind::Claude => "claude" };
    body.push_str(&format!(
        "    if [[ -z \"$_cap_cli\" && -x \"$_cap_entry/{executable}\" && ! -d \"$_cap_entry/{executable}\" ]]; then\n"
    ));
    body.push_str(&format!("      _cap_cli=\"${{_cap_entry:A}}/{executable}\"\n    fi\n  done\n"));
    body.push_str("  if [[ -z \"$_cap_cli\" ]]; then\n");
    body.push_str(&format!("    print -u2 -- {}\n", shell_quote(&format!("找不到原生 {executable} 命令。"))));
    body.push_str("    return 127\n  fi\n");
    body.push_str("  local -x PATH=\"${(j/:/)_cap_paths}\"\n");

    match alias.kind {
        Kind::Claude => body.push_str("  \"$_cap_cli\" --settings \"$_cap_source\" \"$@\"\n"),
        Kind::Codex => {
            let id = profile_name(&alias.name);
            body.push_str(&format!("  local _cap_profile={}\n", shell_quote(&id)));
            body.push_str(&format!("  local _cap_profile_file=\"${{_cap_source:h}}/{id}.config.toml\"\n"));
            body.push_str("  local -x CODEX_HOME=\"${_cap_source:h}\"\n");
            body.push_str("  if [[ -L \"$_cap_profile_file\" ]]; then\n");
            body.push_str("    if [[ \"$(readlink \"$_cap_profile_file\")\" != \"$_cap_source\" ]]; then\n");
            body.push_str(&format!("      print -u2 -- {}\n", shell_quote("Codex profile 路径已被其他配置占用。")));
            body.push_str("      return 1\n    fi\n  elif [[ -e \"$_cap_profile_file\" ]]; then\n");
            body.push_str(&format!("    print -u2 -- {}\n", shell_quote("Codex profile 路径已被其他文件占用。")));
            body.push_str("    return 1\n  elif ! ln -s \"$_cap_source\" \"$_cap_profile_file\"; then\n");
            body.push_str(&format!("    print -u2 -- {}\n", shell_quote("无法登记 Codex 配置 profile。")));
            body.push_str("    return 1\n  fi\n");
            body.push_str("  \"$_cap_cli\" --profile \"$_cap_profile\" \"$@\"\n");
        }
    }
    body.push_str("}\n");
    Ok(body)
}

fn managed_block(text: &str) -> Result<Option<ManagedBlock>> {
    let entries: Vec<_> = lines(text).collect();
    let begins: Vec<_> = entries.iter().enumerate()
        .filter_map(|(index, (_, _, line))| (*line == BEGIN).then_some(index)).collect();
    let ends: Vec<_> = entries.iter().enumerate()
        .filter_map(|(index, (_, _, line))| (*line == END).then_some(index)).collect();
    if begins.is_empty() && ends.is_empty() { return Ok(None); }
    if begins.len() != 1 || ends.len() != 1 || begins[0] >= ends[0] {
        return Err("zsh profile 管理区域标记重复、不完整或顺序错误。".into());
    }
    let start = entries[begins[0]].0;
    let end = entries[ends[0]].1;
    let mut aliases = Vec::new();
    let mut index = begins[0] + 1;
    while index < ends[0] {
        let (entry_start, header_end, line) = entries[index];
        index += 1;
        if line.trim().is_empty() { continue; }
        let payload = marker_payload(line, ENTRY_BEGIN).ok_or("zsh profile 管理区域包含未登记内容。")?;
        let alias = alias_from_payload(payload)?;
        let (entry_footer_start, footer_end, footer) = loop {
            if index >= ends[0] {
                return Err("zsh profile 别名条目缺少结束标记。".into());
            }
            let (footer_start, footer_end, footer) = entries[index];
            index += 1;
            if footer.starts_with(ENTRY_BEGIN) {
                return Err("zsh profile 别名条目发生嵌套。".into());
            }
            if !footer.trim().is_empty() && footer.starts_with(ENTRY_END) {
                break (footer_start, footer_end, footer);
            }
        };
        let actual_body = text.get(header_end..entry_footer_start).ok_or("zsh profile 别名范围无效。")?
            .replace("\r\n", "\n");
        if marker_payload(footer, ENTRY_END) != Some(payload)
            || actual_body != legacy_function(&alias)? {
            return Err(format!("zsh profile 中的面板别名已被修改，拒绝自动管理：{}", alias.name));
        }
        aliases.push(Alias {
            name: alias.name,
            path: alias.path,
            kind: alias.kind,
            start: entry_start,
            end: footer_end,
        });
    }
    let mut names = std::collections::HashSet::new();
    if aliases.iter().any(|alias| !names.insert(alias.name.clone())) {
        return Err("zsh profile 管理区域包含重复别名。".into());
    }
    Ok(Some(ManagedBlock { start, end, entries: aliases }))
}

fn check_syntax(text: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let mut child = Command::new("/bin/zsh")
            .arg("-n")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("无法启动 zsh 语法检查：{error}"))?;
        child.stdin.take().ok_or("无法打开 zsh 语法检查输入。")?
            .write_all(text.as_bytes()).map_err(|error| format!("无法传入 zsh profile：{error}"))?;
        let output = child.wait_with_output().map_err(|error| format!("无法读取 zsh 语法检查结果：{error}"))?;
        if !output.status.success() {
            return Err(format!("zsh profile 语法错误：{}", String::from_utf8_lossy(&output.stderr).trim()));
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = text;
    Ok(())
}

fn unmanaged_names(text: &str, block: Option<&ManagedBlock>) -> Vec<String> {
    let excluded = block.map(|block| block.start..block.end);
    let mut names = Vec::new();
    for (start, _, line) in lines(text) {
        if excluded.as_ref().is_some_and(|range| range.contains(&start)) { continue; }
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') { continue; }
        let name = if let Some(rest) = trimmed.strip_prefix("function ") {
            rest.split(|character: char| character.is_whitespace() || character == '(')
                .next().unwrap_or("")
        } else if let Some((name, _)) = trimmed.split_once("()") {
            name.trim()
        } else if let Some(rest) = trimmed.strip_prefix("alias ") {
            rest.split(|character: char| character.is_whitespace() || character == '=')
                .next().unwrap_or("")
        } else { "" };
        if name.starts_with("codex-") || name.starts_with("claude-") {
            names.push(name.to_owned());
        }
    }
    names
}

fn start_word(value: &str, boundary_before: &mut bool, hard_boundary: &mut bool) {
    if value.is_empty() {
        *boundary_before = *hard_boundary;
        *hard_boundary = false;
    }
}

fn finish_word(
    words: &mut Vec<ShellWord>, value: &mut String, dynamic: &mut bool,
    active: &mut bool, boundary_before: &mut bool,
) {
    if *active {
        words.push(ShellWord {
            value: std::mem::take(value),
            dynamic: std::mem::replace(dynamic, false),
            boundary_before: *boundary_before,
        });
        *active = false;
    }
}

// 仅提取命令参数，不执行 profile，动态或跨命令边界的值交给快速失败策略。
fn shell_words(text: &str) -> Vec<ShellWord> {
    let mut words = Vec::new();
    let mut value = String::new();
    let mut dynamic = false;
    let mut active = false;
    let mut boundary_before = true;
    let mut hard_boundary = true;
    let mut quote = None;
    let mut characters = text.chars().peekable();

    while let Some(character) = characters.next() {
        match quote {
            Some('\'') => {
                if character == '\'' { quote = None; }
                else { value.push(character); }
            }
            Some('"') => match character {
                '"' => quote = None,
                '\\' => match characters.peek().copied() {
                    Some('$' | '`' | '"' | '\\') => value.push(characters.next().unwrap()),
                    Some('\n') => { characters.next(); }
                    _ => value.push(character),
                },
                '$' | '`' => { dynamic = true; value.push(character); }
                _ => value.push(character),
            },
            _ => match character {
                '\'' | '"' => {
                    if !active {
                        start_word(&value, &mut boundary_before, &mut hard_boundary);
                        active = true;
                    }
                    quote = Some(character);
                }
                '\\' => match characters.peek().copied() {
                    Some('\n') => { characters.next(); }
                    Some(escaped) => {
                        if !active {
                            start_word(&value, &mut boundary_before, &mut hard_boundary);
                            active = true;
                        }
                        value.push(escaped);
                        characters.next();
                    }
                    None => value.push(character),
                },
                '#' if !active => {
                    for rest in characters.by_ref() {
                        if rest == '\n' { break; }
                    }
                    hard_boundary = true;
                }
                '\n' => {
                    finish_word(&mut words, &mut value, &mut dynamic, &mut active, &mut boundary_before);
                    hard_boundary = true;
                }
                ';' | '|' | '&' => {
                    finish_word(&mut words, &mut value, &mut dynamic, &mut active, &mut boundary_before);
                    hard_boundary = true;
                }
                character if character.is_whitespace() => {
                    finish_word(&mut words, &mut value, &mut dynamic, &mut active, &mut boundary_before);
                }
                '$' | '`' => {
                    if !active {
                        start_word(&value, &mut boundary_before, &mut hard_boundary);
                        active = true;
                    }
                    dynamic = true;
                    value.push(character);
                }
                _ => {
                    if !active {
                        start_word(&value, &mut boundary_before, &mut hard_boundary);
                        active = true;
                    }
                    value.push(character);
                }
            },
        }
    }
    finish_word(&mut words, &mut value, &mut dynamic, &mut active, &mut boundary_before);
    words
}

// 识别受管区域之外的静态 Claude 配置引用，删除或重命名时避免破坏用户入口。
fn unmanaged_settings(text: &str, block: Option<&ManagedBlock>) -> (Vec<String>, Vec<String>) {
    let unmanaged_text = block.map_or_else(|| text.to_owned(), |block| {
        format!("{}\n{}", &text[..block.start], &text[block.end..])
    });
    let words = shell_words(&unmanaged_text);
    let mut paths = Vec::new();
    let mut warnings = Vec::new();
    let mut index = 0;
    while index < words.len() {
        let option = &words[index];
        let value = if let Some(value) = option.value.strip_prefix("--settings=") {
            Some((value, option.dynamic))
        } else if option.value == "--settings" {
            match words.get(index + 1) {
                Some(argument) if !argument.boundary_before && !argument.value.starts_with('-') => {
                    index += 1;
                    Some((argument.value.as_str(), argument.dynamic))
                }
                _ => {
                    warnings.push("zsh profile 含无法静态解析的 --settings 参数。".into());
                    None
                }
            }
        } else { None };

        if let Some((path, dynamic)) = value {
            if dynamic {
                warnings.push("zsh profile 含动态 --settings 路径，无法安全判断配置引用。".into());
            // zsh 引用按 macOS 的绝对路径语法判断，避免受迁移检查所在系统的盘符规则影响。
            } else if path.starts_with('/') {
                paths.push(path.to_owned());
            } else {
                warnings.push("zsh profile 含相对 --settings 路径，无法安全判断配置引用。".into());
            }
        }
        index += 1;
    }
    paths.sort();
    paths.dedup();
    warnings.sort();
    warnings.dedup();
    (paths, warnings)
}

pub fn parse(text: &str) -> Result<AstResult> {
    check_syntax(text)?;
    let block = managed_block(text)?;
    let (unmanaged_paths, warnings) = unmanaged_settings(text, block.as_ref());
    Ok(AstResult {
        unmanaged_paths,
        unmanaged_names: unmanaged_names(text, block.as_ref()),
        aliases: block.map(|block| block.entries).unwrap_or_default(),
        warnings,
        ..AstResult::default()
    })
}

// 只在用户确认迁移时移除已完整核验的旧区块，保留其余内容和原始换行。
pub(crate) fn without_legacy_aliases(text: &str) -> Result<String> {
    let block = managed_block(text)?.ok_or("未找到旧版面板别名，请刷新清单。")?;
    let updated = format!("{}{}", &text[..block.start], &text[block.end..]);
    check_syntax(&updated)?;
    Ok(updated)
}

#[cfg(test)]
pub(crate) fn legacy_entry(name: &str, path: &str, kind: Kind) -> String {
    let alias = ManagedAlias { name: name.into(), path: path.into(), kind };
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&alias).unwrap());
    let body = legacy_function(&alias).unwrap();
    format!("{BEGIN}\n{ENTRY_BEGIN}{payload}\n{body}{ENTRY_END}{payload}\n{END}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_preserves_surrounding_commands_and_rejects_modified_functions() {
        let block = legacy_entry("codex-研发", "/Users/test/.codex/config.研发.toml", Kind::Codex);
        let text = format!("alias ll='ls -l'\r\n{block}export EDITOR=vim\n");
        assert_eq!(parse(&text).unwrap().aliases[0].name, "codex-研发");
        assert_eq!(without_legacy_aliases(&text).unwrap(), "alias ll='ls -l'\r\nexport EDITOR=vim\n");
        assert!(without_legacy_aliases(&text.replace("return 127", "return 126")).is_err());
        assert!(without_legacy_aliases(&text.replace(END, "")).is_err());
    }

    #[test]
    fn unmanaged_zsh_command_names_are_reported_for_collision_checks() {
        let parsed = parse("function codex-existing() { command codex }\nalias claude-other='claude'\n").unwrap();
        assert_eq!(parsed.unmanaged_names, ["codex-existing", "claude-other"]);
    }

    #[test]
    fn external_settings_paths_are_reported_without_scanning_managed_aliases_or_comments() {
        let text = "# claude --settings /Users/test/comment.json\nclaude --settings '/Users/test/Work Settings/settings.json'\n";
        let parsed = parse(text).unwrap();
        assert_eq!(parsed.unmanaged_paths, ["/Users/test/Work Settings/settings.json"]);
        assert!(parsed.warnings.is_empty());

        let managed = format!("{text}{}", legacy_entry("claude-work", "/Users/test/.claude/settings.work.json", Kind::Claude));
        let parsed = parse(&managed).unwrap();
        assert_eq!(parsed.unmanaged_paths, ["/Users/test/Work Settings/settings.json"]);
        assert!(parsed.warnings.is_empty());
    }

    #[test]
    fn dynamic_or_relative_settings_paths_block_automatic_profile_edits() {
        let parsed = parse("claude --settings \"$HOME/.claude/settings.json\"\n").unwrap();
        assert!(parsed.warnings.iter().any(|warning| warning.contains("动态")));

        let parsed = parse("claude --settings settings.json\n").unwrap();
        assert!(parsed.warnings.iter().any(|warning| warning.contains("相对")));
    }
}
