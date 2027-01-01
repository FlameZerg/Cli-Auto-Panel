mod export;
mod import;
mod metadata;
mod package;
#[cfg(test)]
mod tests;

use crate::{discovery, files, journal, model::*, planner, profile_editor, Engine};
use package::TransferData;
use std::path::Path;
pub(crate) use import::check_names;

const MAX_BUNDLE_BYTES: u64 = 256 * 1024 * 1024;

// 迁移仅接受用户在系统对话框选中的专用文件，防止误将配置或数据库当作保存目标。
fn check_path(path: &Path) -> Result<()> {
    if !path.is_absolute() || !path.extension().and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("capbackup")) {
        return Err("请选择扩展名为 .capbackup 的面板迁移文件。".into());
    }
    files::ensure_parent(path)
}

struct Profile {
    ast: AstResult,
    guard: FileGuard,
}

impl Profile {
    fn read(paths: &Paths) -> Result<Self> {
        let path = paths.profile.clone();
        // 没有 profile 的新机器仍能迁移纯模板或手动登记的配置。
        let (ast, hash, identity) = match files::read(&path)? {
            Some((bytes, identity)) => {
                let text = files::Text::decode(&bytes, paths.shell_profile == ShellProfile::PowerShell)?;
                let ast = profile_editor::parse(&text.value, paths.shell_profile)?;
                (ast, Some(files::hash(&bytes)), Some(identity))
            }
            None => (AstResult::default(), None, None),
        };
        if !ast.errors.is_empty() || !ast.warnings.is_empty() {
            return Err(format!("无法完整确认 shell 入口，请先处理 profile 中的语法或注册问题：{}", path.display()));
        }
        Ok(Self { ast, guard: FileGuard { path, hash, identity } })
    }
}

impl Engine {
    fn transfer_state(&self, request: &TransferRequest) -> Result<PanelState> {
        package::platform(self.paths.shell_profile)?;
        if journal::pending(&self.paths.data)? || self.store.is_legacy() {
            return Err("请先恢复未完成的操作，再迁移数据。".into());
        }
        request.preferences.validate()?;
        let state = self.store.load()?;
        if state.revision != request.expected_revision || state.layout_revision != request.expected_layout_revision
            || state.preferences.as_ref().is_some_and(|p| p != &request.preferences) {
            return Err("配置、布局或偏好已变化，请先刷新清单。".into());
        }
        Ok(state)
    }

    pub fn export_bundle(&mut self, path: &Path, request: TransferRequest) -> Result<()> {
        check_path(path)?;
        let state = self.transfer_state(&request)?;
        let profile = Profile::read(&self.paths)?;
        let inventory = discovery::inventory(&self.paths, &profile.ast, &state);
        let (data, guards) = export::snapshot(&self.paths, &state, inventory, request.preferences.clone())?;
        let bytes = data.encode()?;
        if bytes.len() as u64 > MAX_BUNDLE_BYTES { return Err("迁移包超过 256 MiB 上限。".into()); }
        export::publish(path, &bytes, || {
            // 文件读取和序列化期间发生的变更不能混入同一份快照。
            self.transfer_state(&request)?;
            journal::verify_guard(&profile.guard)?;
            for guard in &guards { journal::verify_guard(guard)?; }
            Ok(())
        })
    }

    pub fn prepare_import(&mut self, path: &Path, request: TransferRequest) -> Result<Preparation> {
        self.preview = None;
        check_path(path)?;
        let state = self.transfer_state(&request)?;
        let (bytes, _) = files::read_limited(path, MAX_BUNDLE_BYTES)?.ok_or("迁移包已不存在。")?;
        let data = TransferData::decode(&bytes)?;
        drop(bytes);
        let profile = Profile::read(&self.paths)?;
        let inventory = discovery::inventory(&self.paths, &profile.ast, &state);
        let (mut plan, text) = planner::start_plan(&self.paths, state, profile.guard.hash.as_deref())?;
        if profile.guard.identity.is_none() {
            // 即使预览时没有 profile，也要防止提交前出现同名命令。
            plan.guards.push(profile.guard);
        }
        let summary = import::prepare(
            &self.paths, &mut plan, &profile.ast, &text, &inventory, data, request.preferences,
        )?;
        self.stage(planner::finish_plan(plan)?, None, Some(summary))
    }
}
