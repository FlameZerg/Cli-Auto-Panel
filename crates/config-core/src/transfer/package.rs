use crate::{
    config_groups, discovery, files, merge_policy, model::*, planner, profile_editor, state,
};
use icu_normalizer::ComposingNormalizer;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::collections::{HashMap, HashSet};

const FORMAT: &str = "cli-auto-panel";
const VERSION: u32 = 1;
const MAX_ITEMS: usize = 10_000;

// 摘要覆盖原始数据段，先核对版本和完整性，再分配配置、模板与绑定。
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TransferBundleV1<'a> {
    format: &'a str,
    version: u32,
    digest: String,
    #[serde(borrow)]
    data: &'a RawValue,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct TransferData {
    pub source: String,
    pub created_at: String,
    pub preferences: PanelPreferences,
    // 数组顺序就是手动顺序。组成员使用文件名，模板引用只在本包内有效。
    pub configs: Vec<PortableConfig>,
    pub templates: Vec<Template>,
    pub groups: Vec<ConfigGroup>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PortableConfig {
    pub kind: Kind,
    pub filename: String,
    pub content: String,
    pub registration: WindowsRegistration,
    pub binding: Option<PortableBinding>,
}

// 绑定直接隶属于文件，避免携带源机器的绝对路径、路径哈希或文件身份。
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PortableBinding {
    pub template_id: String,
    pub merge_priority: MergePriority,
    pub applied_content: String,
    pub applied_revision: u64,
    pub last_hash: String,
    pub overrides: Vec<Vec<String>>,
    pub priority_overrides: Vec<PriorityOverride>,
}

impl From<&Binding> for PortableBinding {
    fn from(binding: &Binding) -> Self {
        Self {
            template_id: binding.template_id.clone(),
            merge_priority: binding.merge_priority,
            applied_content: binding.applied_content.clone(),
            applied_revision: binding.applied_revision,
            last_hash: binding.last_hash.clone(),
            overrides: binding.overrides.clone(),
            priority_overrides: binding.priority_overrides.clone(),
        }
    }
}

// 兼容大小写敏感卷和不敏感卷。只用规范化结果查碰撞，不重写文件名或正文。
pub(super) fn name_key(name: &str) -> String {
    ComposingNormalizer::new_nfc().normalize(&name.to_lowercase()).into_owned()
}

pub(super) fn platform(shell: ShellProfile) -> Result<&'static str> {
    match shell {
        ShellProfile::PowerShell => Ok("Windows"),
        ShellProfile::Zsh => Ok("macOS"),
        ShellProfile::Unsupported => Err("当前平台不支持面板数据迁移。".into()),
    }
}

impl PortableConfig {
    pub fn suffix(&self) -> Result<&str> {
        let suffix = discovery::suffix(self.kind, &self.filename).ok_or("配置文件名与产品类型不符。")?;
        if suffix.eq_ignore_ascii_case("auto")
            || (self.kind == Kind::Claude && suffix.eq_ignore_ascii_case("local"))
            || suffix.chars().any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
            || self.filename.len() > 255 {
            return Err("配置文件名含非法字符、超长或使用了保留名称。".into());
        }
        Ok(suffix)
    }

    pub fn text(&self) -> &str {
        // BOM 只在解析时剥离，写回及比较时均使用文件原文。
        self.content.strip_prefix('\u{feff}').unwrap_or(&self.content)
    }

    fn validate(&self, templates: &HashMap<&str, Kind>, aliases: &mut HashSet<String>) -> Result<()> {
        self.suffix()?;
        if self.content.len() as u64 > files::MAX_BYTES { return Err("配置文件超过 4 MiB。".into()); }
        planner::validate(self.kind, self.text()).map_err(|_| "配置正文格式无效，请检查 TOML 或 JSON。")?;
        let prefix = match self.kind { Kind::Codex => "codex", Kind::Claude => "claude" };
        if !self.registration.manual && self.registration.aliases.is_empty() {
            return Err("配置缺少命令或手动登记入口。".into());
        }
        for alias in &self.registration.aliases {
            let (product, name) = alias.split_once('-').ok_or("别名缺少产品前缀。")?;
            if !product.eq_ignore_ascii_case(prefix) || name.eq_ignore_ascii_case("auto") {
                return Err(format!("别名与产品不符或使用保留命令：{alias}"));
            }
            profile_editor::validate_name(name)?;
            if !aliases.insert(name_key(alias)) { return Err(format!("命令重名：{alias}")); }
        }
        if let Some(binding) = &self.binding {
            if templates.get(binding.template_id.as_str()) != Some(&self.kind) {
                return Err("绑定引用的通用配置缺失或属于其他产品。".into());
            }
            binding.validate(self.kind)?;
        }
        Ok(())
    }
}

impl PortableBinding {
    fn validate(&self, kind: Kind) -> Result<()> {
        if self.last_hash.len() != 64 || !self.last_hash.bytes().all(|c| c.is_ascii_hexdigit())
            || self.applied_revision == 0 {
            return Err("上次同步的版本或文件摘要无效。".into());
        }
        state::next_revision(self.applied_revision)?;
        planner::validate_template("同步基线", kind, &self.applied_content)
            .map_err(|_| "上次同步的通用配置格式无效。")?;
        merge_policy::normalize_rules(kind, &self.priority_overrides)?;
        let protected = self.overrides.iter().map(|path| PriorityOverride {
            path: path.clone(), priority: MergePriority::Current,
        }).collect::<Vec<_>>();
        merge_policy::normalize_rules(kind, &protected)?;
        Ok(())
    }
}

impl TransferData {
    fn validate(&self) -> Result<()> {
        if !matches!(self.source.as_str(), "Windows" | "macOS")
            || chrono::DateTime::parse_from_rfc3339(&self.created_at).is_err() {
            return Err("迁移包来源或创建时间无效。".into());
        }
        self.preferences.validate()?;
        let aliases: usize = self.configs.iter().map(|file| file.registration.aliases.len()).sum();
        if [self.configs.len(), self.templates.len(), self.groups.len(), aliases].into_iter().any(|n| n > MAX_ITEMS) {
            return Err(format!("迁移包中任一类条目不能超过 {MAX_ITEMS} 个。"));
        }
        let mut templates = HashMap::new();
        let mut names = HashSet::new();
        for template in &self.templates {
            if template.id.is_empty() || template.id.len() > 120 || template.revision == 0
                || template.name != template.name.trim() || templates.insert(template.id.as_str(), template.kind).is_some()
                || !names.insert((template.kind, &template.name)) {
                return Err(format!("通用配置标识、版本或名称无效或重复：{}", template.name));
            }
            state::next_revision(template.revision)?;
            planner::validate_template(&template.name, template.kind, &template.content)
                .map_err(|_| format!("通用配置名称、大小或正文无效：{}", template.name))?;
        }
        let mut commands = HashSet::new();
        let mut filenames = HashSet::new();
        let mut files = HashSet::new();
        for config in &self.configs {
            config.validate(&templates, &mut commands).map_err(|e| format!("{}：{e}", config.filename))?;
            if !filenames.insert(name_key(&config.filename)) {
                return Err(format!("配置文件名重复或存在大小写、Unicode 冲突：{}", config.filename));
            }
            files.insert((config.kind, &config.filename));
        }
        let mut group_ids = HashSet::new();
        let mut group_names = HashSet::new();
        for group in &self.groups {
            config_groups::validate_name(&group.name)?;
            if group.id.is_empty() || group.id.len() > 120 || group.name != group.name.trim()
                || !group_ids.insert(&group.id) || !group_names.insert((group.kind, &group.name)) {
                return Err(format!("分组标识或名称无效或重复：{}", group.name));
            }
            for name in &group.config_ids {
                if !files.remove(&(group.kind, name)) {
                    return Err(format!("分组「{}」包含缺失、跨产品或重复的成员：{name}", group.name));
                }
            }
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let raw = serde_json::value::to_raw_value(self).map_err(|e| format!("迁移数据编码失败：{e}"))?;
        let bundle = TransferBundleV1 {
            format: FORMAT, version: VERSION, digest: files::hash(raw.get().as_bytes()), data: &raw,
        };
        serde_json::to_vec(&bundle).map_err(|e| format!("迁移包编码失败：{e}"))
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let bundle: TransferBundleV1 = serde_json::from_slice(bytes).map_err(|_| "迁移包格式无效或内容不完整。")?;
        if bundle.format != FORMAT || bundle.version != VERSION {
            return Err("不支持此迁移包类型或版本。".into());
        }
        if files::hash(bundle.data.get().as_bytes()) != bundle.digest {
            return Err("迁移包完整性校验失败，请重新导出。".into());
        }
        let data: Self = serde_json::from_str(bundle.data.get())
            .map_err(|e| format!("迁移数据结构无效，请检查第 {} 行第 {} 列。", e.line(), e.column()))?;
        data.validate()?;
        Ok(data)
    }
}
