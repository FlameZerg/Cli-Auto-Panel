mod alias_registry;
mod alias_service;
mod binding_recovery;
mod compatibility;
mod config_groups;
mod discovery;
mod files;
mod journal;
mod history_store;
mod layout;
mod merge_json;
mod merge_policy;
mod merge_toml;
pub mod model;
mod planner;
#[cfg(windows)]
mod powershell;
mod profile_editor;
mod preview_fields;
mod rename_service;
mod repository;
mod state;
mod storage_schema;
mod transfer;
mod zsh_profile;

use model::*;
use std::{collections::HashMap, path::{Path, PathBuf}};

struct ReadTarget {
    path: PathBuf,
    kind: Kind,
    error: Option<String>,
}

// 迁入预览在提交前还需重新核对目标目录中出现的大小写和 Unicode 冲突。
struct StagedPlan {
    plan: ApplyPlan,
    importing: bool,
}

pub struct Engine {
    paths: Paths,
    store: repository::Store,
    ast_cache: Option<(String, AstResult)>,
    historical_paths: Option<(u64, Vec<String>)>,
    read_targets: HashMap<String, ReadTarget>,
    preview: Option<StagedPlan>,
}

// 配置目录遵循各 CLI 的环境变量，未设置时使用当前用户默认目录。
fn config_root(variable: &str, default: PathBuf) -> Result<PathBuf> {
    let root = std::env::var_os(variable).filter(|value| !value.is_empty())
        .map(PathBuf::from).unwrap_or(default);
    if !root.is_absolute() { return Err(format!("{variable} 必须是绝对路径。")); }
    Ok(root)
}

impl Engine {
    pub fn open() -> Result<Self> {
        let user = dirs::home_dir().ok_or("无法确定当前用户目录。")?;
        let local = dirs::data_local_dir().ok_or("无法确定当前用户应用数据目录。")?;
        #[cfg(windows)]
        let (shell_profile, profile) = (ShellProfile::PowerShell,
            user.join("Documents/PowerShell/Microsoft.PowerShell_profile.ps1"));
        #[cfg(target_os = "macos")]
        let (shell_profile, profile) = {
            let directory = std::env::var_os("ZDOTDIR").map(PathBuf::from).unwrap_or_else(|| user.clone());
            if !directory.is_absolute() { return Err("ZDOTDIR 必须是绝对路径。".into()); }
            if !directory.is_dir() { return Err(format!("ZDOTDIR 不存在：{}", directory.display())); }
            (ShellProfile::Zsh, directory.join(".zshrc"))
        };
        #[cfg(not(any(windows, target_os = "macos")))]
        let (shell_profile, profile) = (ShellProfile::Unsupported, user.join(".zshrc"));
        let codex_home = config_root("CODEX_HOME", user.join(".codex"))?;
        let claude_home = config_root("CLAUDE_CONFIG_DIR", user.join(".claude"))?;
        let paths = Paths {
            profile,
            shell_profile,
            // 别名配置直接放在实际配置根目录，不再依赖私有盘符或 ccs 子目录。
            codex_root: codex_home.clone(),
            claude_root: claude_home,
            codex_base: codex_home.join("config.toml"),
            data: local.join("CliAutoPanel"),
        };
        let store = repository::Store::open(&paths.data)?;
        Ok(Self { paths, store, ast_cache: None, historical_paths: None, read_targets: HashMap::new(), preview: None })
    }

    fn ast(&mut self) -> Result<(String, AstResult)> {
        let (text, bytes, _) = profile_editor::read(&self.paths.profile, self.paths.shell_profile)?;
        let hash = files::hash(&bytes);
        if let Some((previous, ast)) = &self.ast_cache {
            if previous == &hash { return Ok((hash, ast.clone())); }
        }
        let ast = profile_editor::parse(&text.value, self.paths.shell_profile)?;
        self.ast_cache = Some((hash.clone(), ast.clone()));
        Ok((hash, ast))
    }

    fn describe_orphaned_bindings(
        &mut self, state: &PanelState, ast: &AstResult, inventory: &Inventory,
    ) -> (Vec<OrphanedBinding>, Option<String>) {
        let mut bindings = binding_recovery::orphaned(&self.paths, state, ast, inventory);
        if bindings.iter().all(|binding| binding.filename.is_some()) { return (bindings, None); }
        // 仅在当前资料无法识别文件时读取备份路径，同一业务版本内复用结果。
        if !self.historical_paths.as_ref().is_some_and(|(revision, _)| *revision == state.revision) {
            match self.store.historical_config_paths() {
                Ok(paths) => self.historical_paths = Some((state.revision, paths)),
                Err(error) => return (bindings, Some(error)),
            }
        }
        if let Some((_, paths)) = &self.historical_paths {
            binding_recovery::fill_from_history(&mut bindings, paths);
        }
        (bindings, None)
    }

    pub fn bootstrap(&mut self) -> Result<Bootstrap> {
        self.read_targets.clear();
        let state = self.store.load()?;
        let ast = match self.ast() {
            Ok((_, ast)) => ast,
            Err(error) => AstResult { warnings: vec![error], ..AstResult::default() },
        };
        let mut inventory = discovery::inventory(&self.paths, &ast, &state);
        let (orphaned_bindings, history_warning) = self.describe_orphaned_bindings(&state, &ast, &inventory);
        if let Some(warning) = history_warning { inventory.warnings.push(InventoryWarning::new(warning)); }
        let read_targets: HashMap<_, _> = inventory.configs.iter()
            .map(|config| (config.id.clone(), ReadTarget {
                path: PathBuf::from(&config.path), kind: config.kind, error: config.error.clone(),
            })).collect();
        let snapshot = Bootstrap {
            history: self.store.history(&self.paths.data, &state)?,
            history_error: None,
            state, inventory, orphaned_bindings,
            profile_path: self.paths.profile.to_string_lossy().into(),
            profile_shell: match self.paths.shell_profile {
                ShellProfile::PowerShell => "PowerShell",
                ShellProfile::Zsh => "zsh",
                ShellProfile::Unsupported => "",
            }.into(),
            // 只有旧版面板函数需要迁移，文件名推导出的 cli-auto 命令不计入。
            legacy_zsh_alias_count: if self.paths.shell_profile == ShellProfile::Zsh { ast.aliases.len() } else { 0 },
            // 界面提示与后端路径校验共用同一目录来源，避免前端猜测用户路径。
            codex_root: self.paths.codex_root.to_string_lossy().into(),
            claude_root: self.paths.claude_root.to_string_lossy().into(),
            data_path: self.paths.data.to_string_lossy().into(),
            pending_recovery: journal::pending(&self.paths.data)? || self.store.is_legacy(),
        };
        self.read_targets = read_targets;
        Ok(snapshot)
    }

    fn register_aliases(&mut self) -> Result<()> {
        let (hash, ast) = self.ast()?;
        alias_registry::refresh(&self.paths, &hash, &ast)
    }

    // 用户显式刷新或完成恢复时，按最终磁盘状态重试。普通启动只读清单。
    pub fn refresh(&mut self) -> Result<Bootstrap> {
        let mut snapshot = self.bootstrap()?;
        if self.paths.shell_profile == ShellProfile::Zsh && !snapshot.pending_recovery {
            if let Err(error) = self.register_aliases() {
                snapshot.inventory.warnings.push(InventoryWarning::new(format!("命令注册未完成。{error}")));
            }
        }
        Ok(snapshot)
    }

    pub fn read_config(&self, id: &str) -> Result<Document> {
        // 清单只缓存受管身份；每次打开重读目标正文和哈希，写入前仍独立重扫校验。
        let entry = self.read_targets.get(id).ok_or("文件不在受管清单中，请刷新清单。")?;
        if let Some(error) = &entry.error { return Err(error.clone()); }
        let path = discovery::managed_path(&self.paths, &entry.path, entry.kind)?;
        if path != entry.path { return Err("配置路径已变化，请刷新清单。".into()); }
        let (bytes, _) = files::read(&path)?.ok_or("配置文件不存在。")?;
        let content = files::Text::decode(&bytes, false)?.value;
        let hash = files::hash(&bytes);
        let mut notices = Vec::new();
        if let Err(error) = planner::validate(entry.kind, &content) {
            notices.push(format!("{error} 可在编辑器中修复后重新保存。"));
        }
        Ok(Document { content, hash, notices })
    }

    // 只读预览采用草稿优先级，与保存共用三方合并；取消应用直接返回原文。
    pub fn preview_merge(
        &self, kind: Kind, content: &str, template: Option<&str>, config_id: Option<&str>,
        template_id: Option<&str>, merge_priority: MergePriority, priority_overrides: Option<&[PriorityOverride]>,
        original_content: Option<&str>,
    ) -> Result<MergePreview> {
        let state = self.store.load()?;
        let binding = config_id.and_then(|id| state.bindings.iter().find(|b| b.config_id == id));
        if let Some(id) = template_id {
            let selected = state.templates.iter().find(|template| template.id == id).ok_or("通用配置不存在。")?;
            if selected.kind != kind { return Err("不能跨 Codex / Claude 预览通用配置。".into()); }
            if template != Some(selected.content.as_str()) {
                return Err("通用配置已变化，请刷新后重新预览。".into());
            }
        } else if let Some(old) = binding {
            if state.templates.iter().any(|t| t.id == old.template_id && t.kind != kind) {
                return Err("不能跨 Codex / Claude 预览通用配置。".into());
            }
        }
        // 旧版预览只传正文，确认与原绑定的通用配置完全一致时才沿用其规则。
        let selected_id = template_id.or_else(|| {
            let old = binding?;
            state.templates.iter().find(|t| t.id == old.template_id && Some(t.content.as_str()) == template)
                .map(|t| t.id.as_str())
        });
        let rules = planner::draft_rules(binding, selected_id, priority_overrides);
        // 打开时的原文只用于识别本轮编辑，三方合并仍使用绑定中已应用的通用配置。
        let original = original_content.filter(|old| merge_priority == MergePriority::Template && *old != content);
        let mut fields = preview_fields::PreviewFields { original, ..Default::default() };
        let (after, _, priority_overrides) = planner::merge_config(kind, content, binding, template, merge_priority, rules, Some(&mut fields))
            .map_err(|error| match binding.and_then(|b| b.config_path.as_ref()) {
                Some(path) => format!("{path}：{error}"),
                None => error,
            })?;
        Ok(MergePreview { after, locations: fields.locations, priority_overrides, overwritten_paths: fields.overwritten_paths })
    }

    pub fn prepare(&mut self, request: ChangeRequest) -> Result<Preparation> {
        self.preview = None;
        if journal::pending(&self.paths.data)? || self.store.is_legacy() {
            return Err("必须先恢复未完成操作并完成存储迁移，再创建新的修改计划。".into());
        }
        if layout::is_change(&request.change) { return Err("列表布局请使用轻量保存入口。".into()); }
        let state = self.store.load()?;
        let backup = if let Change::RestoreBackup { id } = &request.change {
            let backup = self.store.backup(&self.paths.data, id)?;
            self.validate_plan_paths(&backup, false)?;
            Some(backup)
        } else { None };
        // 删除模板及恢复不依赖配置清单。
        let metadata_only = matches!(&request.change,
            Change::DeleteTemplate { .. } | Change::RestoreBackup { .. });
        let (profile_hash, ast, inventory) = if metadata_only {
            (String::new(), AstResult::default(), Inventory { configs: Vec::new(), warnings: Vec::new() })
        } else {
            let (hash, ast) = self.ast()?;
            let inventory = discovery::inventory(&self.paths, &ast, &state);
            (hash, ast, inventory)
        };
        let (orphaned, history_warning) = match &request.change {
            Change::SaveTemplate { id: Some(_), .. } | Change::RemoveOrphanedBinding { .. } =>
                self.describe_orphaned_bindings(&state, &ast, &inventory),
            _ => (Vec::new(), None),
        };
        let mut plan = planner::prepare(&self.paths, state, &inventory, &ast, &profile_hash, request,
            backup.as_ref(), &orphaned)?;
        if let Some(warning) = history_warning { plan.notices.push(warning); }
        self.stage(plan, backup.as_ref(), None)
    }

    // 整包导入复用普通变更的路径校验、无变化判断与唯一可提交预览。
    fn stage(&mut self, plan: ApplyPlan, backup: Option<&ApplyPlan>, transfer: Option<ImportSummary>) -> Result<Preparation> {
        let importing = transfer.is_some();
        if importing { transfer::check_names(&self.paths, &plan)?; }
        if planner::unchanged(&plan)? {
            return Ok(Preparation::Unchanged { notices: plan.notices });
        }
        self.validate_plan_paths(&plan, false)?;
        if importing { history_store::encode(&plan)?; }
        // 反向计划中的删除项正是原操作新建的文件。用捕获到的身份逐一核对，禁止误删同内容的替换文件。
        if let Some(backup) = backup.filter(|b| b.format_version == 2 && plan.files.iter().any(|f| f.after.is_none())) {
            let identities = self.store.created_identities(&backup.id)?;
            for change in plan.files.iter().filter(|file| file.after.is_none()) {
                let expected = identities.get(&change.path).ok_or("新文件归属凭据缺失，禁止自动删除。")?;
                if change.before_identity.as_ref() != Some(expected) {
                    return Err("新建文件已被替换，禁止通过撤销删除不属于本次操作的文件。".into());
                }
            }
        }
        // 差异生成失败时不保留可提交计划，避免失败请求遗留有效写入入口。
        let preview = self.preview(&plan, transfer)?;
        self.preview = Some(StagedPlan { plan, importing });
        Ok(Preparation::Ready(preview))
    }

    // 按编号释放已取消的预览，迟到的取消请求不能清掉下一份计划。
    pub fn discard_preview(&mut self, id: &str) {
        if self.preview.as_ref().is_some_and(|staged| staged.plan.id == id) {
            self.preview = None;
        }
    }

    pub fn update_layout(&mut self, request: ChangeRequest) -> Result<LayoutOutcome> {
        if journal::pending(&self.paths.data)? || self.store.is_legacy() {
            return Err("存在未完成操作，禁止保存布局。".into());
        }
        let current = self.store.load()?;
        if current.revision != request.expected_revision
            || current.layout_revision != request.expected_layout_revision {
            return Err("业务或布局版本已变化，请刷新后重试。".into());
        }
        let inventory = if matches!(&request.change,
            Change::ReorderConfigs { .. } | Change::AssignConfigGroup { .. }) {
            let (_, ast) = self.ast()?;
            discovery::inventory(&self.paths, &ast, &current)
        } else { Inventory { configs: Vec::new(), warnings: Vec::new() } };
        let next = layout::prepare(&current, &inventory, request.change)?;
        self.store.save_layout(&current, &next)?;
        // 返回已提交的小份布局投影，不重新扫描配置和历史正文。
        let (history, history_error) = match self.store.history(&self.paths.data, &next) {
            Ok(history) => (Some(history), None),
            Err(error) => (None, Some(format!(
                "布局已保存，但历史索引暂不可用，恢复入口已暂停；请刷新清单，不要重复保存：{error}"
            ))),
        };
        Ok(LayoutOutcome {
            layout_revision: next.layout_revision, config_order: next.config_order,
            preferences: next.preferences,
            template_order: next.template_order, config_groups: next.config_groups, history, history_error,
        })
    }

    fn preview(&self, plan: &ApplyPlan, transfer: Option<ImportSummary>) -> Result<Preview> {
        let mut files = Vec::new();
        for change in &plan.files {
            if change.before == change.after { continue; }
            let before = change.before.as_deref().map(|b| self.preview_text(b, &change.path))
                .transpose()?.unwrap_or_default();
            let after = change.after.as_deref().map(|b| self.preview_text(b, &change.path))
                .transpose()?.unwrap_or_default();
            files.push(PreviewFile {
                path: change.path.to_string_lossy().into(),
                action: match (&change.before, &change.after) {
                    (None, Some(_)) => "新建", (Some(_), None) => "真实删除", _ => "更新",
                }.into(),
                before, after,
            });
        }
        // 按 ID 配对，剩余的旧模板是删除项，按原顺序展示被移除的内容。
        let mut previous: HashMap<_, _> = plan.before_state.templates.iter().map(|t| (&t.id, t)).collect();
        let mut changes = Vec::new();
        for next in &plan.after_state.templates {
            let old = previous.remove(&next.id);
            if old.is_some_and(|t| t.content == next.content && t.name == next.name) { continue; }
            changes.push((next, "元数据", old.map_or("", |t| t.content.as_str()), next.content.as_str()));
        }
        for old in &plan.before_state.templates {
            if previous.contains_key(&old.id) {
                changes.push((old, "删除模板", old.content.as_str(), ""));
            }
        }
        // 导入和整包撤销都可能包含跨产品同名模板，单模板编辑仍按原路径定位草稿。
        let show_product = transfer.is_some() || changes.len() > 1;
        for (template, action, before, after) in changes {
            let product = if show_product {
                match template.kind { Kind::Codex => "Codex / ", Kind::Claude => "Claude / " }
            } else { "" };
            files.push(PreviewFile {
                path: format!("通用配置库 / {product}{}", template.name), action: action.into(),
                before: before.into(), after: after.into(),
            });
        }
        let priority_changes = merge_policy::priority_changes(plan);
        Ok(Preview { id: plan.id.clone(), label: plan.label.clone(), files, priority_changes, transfer, notices: plan.notices.clone() })
    }

    fn preview_text(&self, encoded: &str, path: &Path) -> Result<String> {
        let bytes = files::unpack(encoded)?;
        // 编辑仍需合法编码，删除与恢复可用备份中的原始字节。
        Ok(match files::Text::decode(&bytes, path == self.paths.profile
            && self.paths.shell_profile == ShellProfile::PowerShell) {
            Ok(text) => text.value,
            Err(error) => format!("无法预览正文（{} 字节）：{error}", bytes.len()),
        })
    }

    fn validate_plan_paths(&self, plan: &ApplyPlan, recovering: bool) -> Result<()> {
        if !matches!(plan.format_version, 1 | 2) {
            return Err("不支持此恢复记录版本，禁止写入。".into());
        }
        uuid::Uuid::parse_str(&plan.id).map_err(|_| "操作日志编号不合法，禁止恢复。")?;
        let mut seen = std::collections::HashSet::new();
        for change in &plan.files {
            for encoded in [&change.before, &change.after].into_iter().flatten() {
                if files::unpack(encoded)?.len() as u64 > files::MAX_BYTES {
                    return Err("操作结果超过单文件大小限制，未执行写入。".into());
                }
            }
            if !seen.insert(discovery::key(&change.path)) {
                return Err("操作计划重复写入同一路径，已停止。".into());
            }
            if change.path == self.paths.profile { continue; }
            if change.path == self.paths.codex_base && change.before == change.after { continue; }
            let codex = discovery::managed_path(&self.paths, &change.path, Kind::Codex)
                .is_ok_and(|resolved| resolved == change.path);
            let claude = discovery::managed_path(&self.paths, &change.path, Kind::Claude)
                .is_ok_and(|resolved| resolved == change.path);
            if !codex && !claude && !(recovering && discovery::is_retired_recovery_path(&self.paths, &change.path)) {
                return Err("操作计划含有范围外文件，已禁止提交。".into());
            }
        }
        for guard in &plan.guards {
            if !seen.insert(discovery::key(&guard.path)) {
                return Err("操作计划的只读依赖与写入目标重复。".into());
            }
            if guard.path == self.paths.profile || guard.path == self.paths.codex_base { continue; }
            let allowed = [Kind::Codex, Kind::Claude].into_iter().any(|kind| {
                discovery::managed_path(&self.paths, &guard.path, kind)
                    .is_ok_and(|resolved| resolved == guard.path)
            });
            if !allowed && !(recovering && discovery::is_retired_recovery_path(&self.paths, &guard.path)) {
                return Err("恢复记录包含范围外的只读依赖。".into());
            }
        }
        Ok(())
    }

    pub fn commit(&mut self, id: &str) -> Result<CommitOutcome> {
        uuid::Uuid::parse_str(id).map_err(|_| "操作编号无效。")?;
        if !self.preview.as_ref().is_some_and(|staged| staged.plan.id == id) {
            // 响应丢失后复用提交凭据，允许重试幂等的命令注册。
            if self.store.current_operation(id)? {
                let saved = self.store.backup(&self.paths.data, id)?;
                if !self.store.committed(&saved, None)? { return Err("提交凭据不完整，禁止重复操作。".into()); }
                let warnings = if journal::pending(&self.paths.data)? {
                    vec!["操作已提交，仍有恢复日志待清理，请使用恢复入口。".into()]
                } else { Vec::new() };
                return Ok(self.commit_outcome(&saved, warnings));
            }
            return Err("没有对应的可提交计划；请刷新确认真实状态，勿重复执行未知结果的操作。".into());
        }
        let StagedPlan { plan, importing } = self.preview.take().ok_or("操作计划已失效。")?;
        self.validate_plan_paths(&plan, false)?;
        if importing { transfer::check_names(&self.paths, &plan)?; }
        self.read_targets.clear();
        let warning = journal::commit(&self.paths.data, &mut self.store, &plan)?;
        self.ast_cache = None;
        Ok(self.commit_outcome(&plan, warning.into_iter().collect()))
    }

    fn commit_outcome(&mut self, plan: &ApplyPlan, mut warnings: Vec<String>) -> CommitOutcome {
        let id = &plan.id;
        // 提交凭据落盘且恢复日志清理完成后才发布入口。注册故障不能触发源文件回滚。
        if self.paths.shell_profile == ShellProfile::Zsh && warnings.is_empty() && alias_registry::affected(plan) {
            if let Err(error) = self.register_aliases() {
                warnings.push(format!("配置已保存，命令注册未完成。{error} 请处理后点击「刷新清单」重试。"));
            }
        }
        // 提交成功与刷新成功分开表达，刷新错误不再伪装成保存失败。
        match self.bootstrap() {
            Ok(snapshot) => CommitOutcome { id: id.into(), snapshot: Some(snapshot), warnings, refresh_error: None },
            Err(error) => CommitOutcome { id: id.into(), snapshot: None, warnings, refresh_error: Some(error) },
        }
    }

    pub fn recover(&mut self) -> Result<Bootstrap> {
        self.preview = None;
        self.read_targets.clear();
        let mut refresh_aliases = false;
        if journal::pending(&self.paths.data)? {
            let (plan, manifest) = journal::pending_plan(&self.paths.data)?;
            self.validate_plan_paths(&plan, true)?;
            journal::recover(&self.paths.data, &mut self.store, &plan, &manifest)?;
            refresh_aliases = alias_registry::affected(&plan);
        }
        self.store.migrate_if_ready(&self.paths.data)?;
        self.ast_cache = None;
        self.historical_paths = None;
        if refresh_aliases { self.refresh() } else { self.bootstrap() }
    }
}
