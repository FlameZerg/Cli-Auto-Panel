//! macOS 命令由已安装的 cli-auto 发布，面板只提供本次核对过的配置路径和冲突名称。
use crate::{files, model::{ApplyPlan, AstResult, Paths, Result}};
use serde::Deserialize;
use std::{path::{Path, PathBuf}, process::Command};

const SETUP: &str = "请更新 cli-auto 并在其目录的外层 zsh 中执行一次 source ./install-macos.zsh。";

#[derive(Deserialize)]
struct Installation {
    version: u32,
    root: PathBuf,
    bin_dir: PathBuf,
    shell_rc: PathBuf,
    codex_root: PathBuf,
    claude_root: PathBuf,
    alias_refresh: Option<Refresh>,
}

#[derive(Deserialize)]
struct Refresh {
    python: PathBuf,
}

pub(crate) fn affected(plan: &ApplyPlan) -> bool {
    // 手动导入已有文件时正文是只读依赖，同样需要首次注册。
    plan.files.iter().any(|file| file.before != file.after)
        || plan.after_state.imports.len() > plan.before_state.imports.len()
}

#[cfg(unix)]
fn check_private(home: &Path, directory: &Path, manifest: &Path) -> Result<()> {
    use std::{fs, os::unix::fs::MetadataExt};
    let owner = fs::metadata(home).map_err(|e| format!("无法核对用户目录：{e}"))?.uid();
    for path in [directory, manifest] {
        let meta = fs::symlink_metadata(path).map_err(|e| format!("无法核对安装记录：{e}。{SETUP}"))?;
        if files::is_reparse(&meta) || meta.uid() != owner || meta.mode() & 0o077 != 0 {
            return Err(format!("cli-auto 安装记录必须由当前用户独占。{SETUP}"));
        }
    }
    Ok(())
}

fn command(home: &Path, paths: &Paths, hash: &str, ast: &AstResult) -> Result<Command> {
    let directory = home.join(".local/share/cli-auto");
    let manifest = directory.join("macos-install.json");
    #[cfg(unix)]
    check_private(home, &directory, &manifest)?;
    let (bytes, _) = files::read(&manifest)?.ok_or_else(|| format!("缺少 cli-auto 安装记录。{SETUP}"))?;
    let install: Installation = serde_json::from_slice(&bytes)
        .map_err(|_| format!("cli-auto 安装记录不完整。{SETUP}"))?;
    let refresh = install.alias_refresh.ok_or_else(|| format!("当前 cli-auto 尚未启用自动注册。{SETUP}"))?;
    let script = install.root.join("macos_alias_install.py");
    if install.version != 3 || install.bin_dir != directory.join("macos-bin")
        || !install.root.is_absolute() || !script.is_file()
        || !refresh.python.is_absolute() || !refresh.python.is_file() {
        return Err(format!("cli-auto 安装目录、解释器或刷新脚本不可用。{SETUP}"));
    }
    if install.shell_rc != paths.profile {
        return Err("面板与 cli-auto 使用的 .zshrc 不一致，请核对 ZDOTDIR。".into());
    }
    for (actual, installed, variable) in [
        (&paths.codex_root, &install.codex_root, "CODEX_HOME"),
        (&paths.claude_root, &install.claude_root, "CLAUDE_CONFIG_DIR"),
    ] {
        let directory = actual.canonicalize().map_err(|e| format!("无法核对 {variable}：{e}"))?;
        if !installed.is_absolute() || !directory.is_dir() || !installed.canonicalize().is_ok_and(|path| path == directory) {
            return Err(format!("面板与 cli-auto 的配置目录不一致，请核对 {variable}。"));
        }
    }
    // 安装记录确定解释器和脚本。独立传参，避免执行 .zshrc 或解释路径中的 shell 字符。
    let mut command = Command::new(refresh.python);
    command.args(["-B", "-E", "-X", "utf8"]).arg(script).arg("--refresh")
        .arg(&paths.profile).arg(hash).arg(&paths.codex_root).arg(&paths.claude_root)
        .args(&ast.unmanaged_names).args(ast.aliases.iter().map(|alias| &alias.name));
    Ok(command)
}

pub(crate) fn refresh(paths: &Paths, hash: &str, ast: &AstResult) -> Result<()> {
    #[cfg(not(test))]
    let home = dirs::home_dir().ok_or("无法确定当前用户目录。")?;
    // 临时引擎只能读取自己的安装记录，隔离测试不能接触用户的 cli-auto。
    #[cfg(test)]
    let home = paths.data.parent().ok_or("缺少测试目录。")?.to_path_buf();
    let output = command(&home, paths, hash, ast)?.output()
        .map_err(|e| format!("无法启动 cli-auto 注册程序：{e}。{SETUP}"))?;
    if output.status.success() { return Ok(()); }
    let reason = String::from_utf8_lossy(&output.stderr);
    let reason = reason.trim();
    if reason.is_empty() { return Err(format!("cli-auto 注册程序退出（{}）。", output.status)); }
    Err(reason.chars().take(2000).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::ShellProfile, zsh_profile};
    use std::fs;

    #[test]
    fn registration_uses_installed_paths_and_literal_arguments() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path();
        let data = home.join(".local/share/cli-auto");
        let root = home.join("cli-auto user's 目录");
        let paths = Paths {
            profile: home.join(".zshrc"), shell_profile: ShellProfile::Zsh,
            codex_root: home.join(".codex"), claude_root: home.join(".claude"),
            codex_base: home.join(".codex/config.toml"), data: home.join("data"),
        };
        for path in [&data, &root, &paths.codex_root, &paths.claude_root] {
            fs::create_dir_all(path).unwrap();
        }
        let manifest = data.join("macos-install.json");
        let script = root.join("macos_alias_install.py");
        fs::write(&script, "").unwrap();
        let python = std::env::current_exe().unwrap();
        let install = serde_json::json!({
            "version":3, "root":root, "bin_dir":data.join("macos-bin"), "shell_rc":paths.profile,
            "codex_root":paths.codex_root, "claude_root":paths.claude_root, "alias_refresh":{"python":python}
        });
        fs::write(&manifest, install.to_string()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&data, fs::Permissions::from_mode(0o700)).unwrap();
            fs::set_permissions(&manifest, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let text = format!("alias codex-manual='echo existing'\n{}",
            zsh_profile::legacy_entry("claude-work", "/Users/test/settings.work.json", crate::model::Kind::Claude));
        let ast = zsh_profile::parse(&text).unwrap();
        let hash = files::hash(text.as_bytes());
        let built = command(home, &paths, &hash, &ast).unwrap();
        assert_eq!(built.get_program(), python.as_os_str());
        let args: Vec<_> = built.get_args().map(|value| value.to_str().unwrap()).collect();
        assert_eq!(args, ["-B", "-E", "-X", "utf8", script.to_str().unwrap(), "--refresh",
            paths.profile.to_str().unwrap(), &hash, paths.codex_root.to_str().unwrap(),
            paths.claude_root.to_str().unwrap(), "codex-manual", "claude-work"]);
        let other = Paths { codex_root: home.to_owned(), ..paths.clone() };
        assert!(command(home, &other, &hash, &ast).unwrap_err().contains("CODEX_HOME"));
        let other = Paths { profile: home.join("other"), ..paths };
        assert!(command(home, &other, &hash, &ast).unwrap_err().contains("ZDOTDIR"));
    }
}
