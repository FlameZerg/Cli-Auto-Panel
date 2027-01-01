use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Codex,
    Claude,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellProfile {
    PowerShell,
    Zsh,
    Unsupported,
}

// 缺省保持既有的手动配置优先；未知优先级由反序列化直接拒绝。
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum MergePriority {
    #[default]
    Current,
    Template,
}

impl MergePriority {
    fn is_current(&self) -> bool { *self == Self::Current }
}

// 显式记录用户选择的来源，文件默认值变化时仍独立生效。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PriorityOverride {
    pub path: Vec<String>,
    pub priority: MergePriority,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Template {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub content: String,
    pub revision: u64,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    pub config_id: String,
    // 新绑定保存文件路径，入口消失后仍能显示文件名；旧记录缺省时按已有路径查找。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_path: Option<String>,
    pub template_id: String,
    // 省略默认值，保持旧数据库及历史备份的序列化结果不变。
    #[serde(default, skip_serializing_if = "MergePriority::is_current")]
    pub merge_priority: MergePriority,
    pub applied_content: String,
    pub applied_revision: u64,
    pub last_hash: String,
    // 当前优先保护本地修改与删除；通用优先重新计算，缺省兼容旧数据库与历史备份。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<Vec<String>>,
    // 与自动保护记录分开保存，空列表兼容历史快照。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub priority_overrides: Vec<PriorityOverride>,
}

// 分组只组织同一产品下的配置卡片，不参与模板绑定或真实文件布局。
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigGroup {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub config_ids: Vec<String>,
}

// 使用整数百分比，避免不同 WebView 的浮点舍入影响重复导入比较。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PanelPreferences {
    pub theme: String,
    pub palette: String,
    pub language: String,
    pub zoom_percent: u16,
    pub auto_sort_configs: bool,
}

impl PanelPreferences {
    pub(crate) fn validate(&self) -> Result<()> {
        if !matches!(self.theme.as_str(), "light" | "dark")
            || !matches!(self.palette.as_str(), "jade" | "ocean" | "violet" | "rose" | "amber" | "slate" | "coral" | "cyan")
            || !matches!(self.language.as_str(), "zh" | "en")
            || !(50..=200).contains(&self.zoom_percent) || self.zoom_percent % 10 != 0 {
            return Err("面板偏好中的主题、配色、语言或缩放无效。".into());
        }
        Ok(())
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelState {
    pub revision: u64,
    // 布局独立计版，拖拽和分组不再使配置撤销失效。
    #[serde(default, skip_serializing_if = "is_zero")]
    pub layout_revision: u64,
    pub templates: Vec<Template>,
    pub bindings: Vec<Binding>,
    #[serde(default)]
    pub imports: Vec<ImportedConfig>,
    // 别名配置的自定义显示顺序：跨应用类型全局一份，按配置 id 登记。
    // 空列表不序列化，保证与旧版本数据库及旧备份的状态比对仍完全一致。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub config_order: Vec<String>,
    // 缺省和空值均兼容旧数据库及旧备份，避免新增字段破坏历史状态比较。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub config_groups: Vec<ConfigGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub template_order: Vec<String>,
    // 旧用户的偏好在 WebView 中，首次导入新偏好后由布局事务接管。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferences: Option<PanelPreferences>,
}

fn is_zero(value: &u64) -> bool { *value == 0 }
fn is_false(value: &bool) -> bool { !*value }

#[derive(Clone, Deserialize, Serialize)]
pub struct ImportedConfig {
    pub path: String,
    pub kind: Kind,
    // macOS 仅按文件名注册命令，原 Windows 入口只用于往返迁移。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<WindowsRegistration>,
}

// 同一文件可以既有手动登记又有多条命令，二者须独立保留。
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsRegistration {
    pub manual: bool,
    pub aliases: Vec<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Alias {
    pub name: String,
    pub path: String,
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct AstResult {
    pub aliases: Vec<Alias>,
    #[serde(default, rename = "unmanagedPaths")]
    pub unmanaged_paths: Vec<String>,
    #[serde(default, rename = "unmanagedNames")]
    pub unmanaged_names: Vec<String>,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigEntry {
    pub id: String,
    pub path: String,
    pub kind: Kind,
    pub aliases: Vec<String>,
    // 按文件名推导的候选命令，不能当作已注册的 shell 函数操作。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cli_auto_command: Option<String>,
    pub hash: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrphanedBinding {
    pub config_id: String,
    pub template_id: String,
    pub filename: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inventory {
    pub configs: Vec<ConfigEntry>,
    pub warnings: Vec<InventoryWarning>,
}

#[derive(Clone, Serialize)]
pub struct InventoryWarning {
    pub id: String,
    pub message: String,
}

impl InventoryWarning {
    pub(crate) fn new(message: String) -> Self {
        // 界面仅持久化关闭标识，避免重复保存诊断原文。
        Self { id: crate::files::hash(message.as_bytes()), message }
    }
}

#[derive(Clone)]
pub struct Paths {
    pub profile: PathBuf,
    pub shell_profile: ShellProfile,
    pub codex_root: PathBuf,
    pub claude_root: PathBuf,
    pub codex_base: PathBuf,
    pub data: PathBuf,
}

#[derive(Clone, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Change {
    SaveTemplate {
        id: Option<String>,
        name: String,
        kind: Kind,
        content: String,
    },
    DeleteTemplate { id: String },
    SaveConfig {
        id: String,
        // 缺省时沿用原文件名，兼容不包含重命名请求的保存操作。
        name: Option<String>,
        content: String,
        template_id: Option<String>,
        // 旧请求未指定优先级时沿用原有的当前配置优先行为。
        #[serde(default)]
        merge_priority: MergePriority,
        // 缺省沿用同一绑定的规则，显式空列表清空规则。
        priority_overrides: Option<Vec<PriorityOverride>>,
        expected_hash: String,
    },
    CreateAlias {
        kind: Kind,
        name: String,
        content: String,
        template_id: Option<String>,
        #[serde(default)]
        merge_priority: MergePriority,
        priority_overrides: Option<Vec<PriorityOverride>>,
    },
    RemoveAlias { name: String },
    // macOS 只迁移旧面板登记的函数，命令发布由 cli-auto 的安装器负责。
    MigrateZshAliases,
    DeleteConfig { id: String, expected_hash: String },
    ForgetConfig { id: String },
    RemoveOrphanedBinding { config_id: String, template_id: String },
    ImportConfig { path: String, kind: Kind },
    RestoreBackup { id: String },
    SavePreferences { preferences: PanelPreferences },
    // 应用拖拽排序：一份模板显示顺序、一份别名配置显示顺序，均为全量 id 列表。
    ReorderTemplates { kind: Kind, order: Vec<String> },
    ReorderConfigs { order: Vec<String> },
    // 分组重排仅修改既有布局数组，不新增顺序字段或触碰成员文件。
    ReorderConfigGroups { kind: Kind, order: Vec<String> },
    // 分组操作只提交面板元数据，不改写配置文件或命令入口。
    SaveConfigGroup { id: Option<String>, name: String, kind: Kind },
    DeleteConfigGroup { id: String },
    AssignConfigGroup { config_id: String, group_id: Option<String> },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequest {
    pub expected_revision: u64,
    pub expected_layout_revision: u64,
    pub change: Change,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TransferRequest {
    pub expected_revision: u64,
    pub expected_layout_revision: u64,
    pub preferences: PanelPreferences,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileGuard {
    pub path: PathBuf,
    pub hash: Option<String>,
    pub identity: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct ConfigIdentityChange {
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct CreatedFile {
    pub path: PathBuf,
    pub identity: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    pub path: PathBuf,
    pub before: Option<String>,
    pub after: Option<String>,
    pub before_identity: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyPlan {
    #[serde(default = "legacy_plan_version")]
    pub format_version: u32,
    pub id: String,
    pub label: String,
    pub created_at: String,
    pub before_state: PanelState,
    pub after_state: PanelState,
    pub files: Vec<FileChange>,
    // 只读依赖仅保存哈希与身份，不再重复备份两份完整正文。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guards: Vec<FileGuard>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub identity_changes: Vec<ConfigIdentityChange>,
    // 旧版全量布局撤销不能冒充可与后续布局安全合并的新格式操作。
    #[serde(default, skip_serializing_if = "is_false")]
    pub layout_snapshot: bool,
    // 首次迁入前的偏好尚未入库，撤销时一并恢复，兼容旧日志。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_preferences: Option<PanelPreferences>,
    // 仅记录警告和错误，禁止记录普通状态、进度或成功等不重要的消息。
    pub notices: Vec<String>,
}

fn legacy_plan_version() -> u32 { 1 }

// 位置只在本次预览中有效，路径使用解析后的完整键段。
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldLocation {
    pub path: Vec<String>,
    pub start_line: usize,
    pub end_line: usize,
    // 列按 CodeMirror 的 UTF-16 码元计数，区分同一行中的多个键。
    pub start_column: usize,
    pub array: bool,
}

#[derive(Default, Serialize)]
pub struct FieldLocations {
    pub current: Vec<FieldLocation>,
    pub template: Vec<FieldLocation>,
    pub after: Vec<FieldLocation>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergePreview {
    pub after: String,
    pub locations: Option<FieldLocations>,
    // 草稿同步清理已与通用值相同的当前优先规则。
    pub priority_overrides: Vec<PriorityOverride>,
    // 仅传回本次用户修改且将被通用配置覆盖的键段，不在绑定中保存临时位置。
    pub overwritten_paths: Vec<Vec<String>>,
}

#[derive(Serialize)]
pub struct PriorityChange {
    pub file: String,
    pub path: Vec<String>,
    pub before: Option<MergePriority>,
    pub after: Option<MergePriority>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewFile {
    pub path: String,
    pub action: String,
    pub before: String,
    pub after: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub id: String,
    pub label: String,
    pub files: Vec<PreviewFile>,
    pub priority_changes: Vec<PriorityChange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transfer: Option<ImportSummary>,
    // 预览只传递计划中的警告和错误，不附加普通操作消息。
    pub notices: Vec<String>,
}

// 预览汇总只传递来源、数量与变更提示，正文仍走原有只读差异。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSummary {
    pub source: String,
    pub created_at: String,
    pub added: usize,
    pub updated: usize,
    pub reused: usize,
    pub templates: usize,
    pub groups: usize,
    pub bindings: usize,
    pub preferences: PanelPreferences,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum Preparation {
    Ready(Preview),
    Unchanged { notices: Vec<String> },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: String,
    pub label: String,
    pub created_at: String,
    pub can_restore: bool,
    pub legacy: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitOutcome {
    pub id: String,
    pub snapshot: Option<Bootstrap>,
    pub warnings: Vec<String>,
    pub refresh_error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutOutcome {
    pub layout_revision: u64,
    pub preferences: Option<PanelPreferences>,
    pub config_order: Vec<String>,
    pub template_order: Vec<String>,
    pub config_groups: Vec<ConfigGroup>,
    // 布局已提交与历史索引可用性分开表达，后续读取失败不能伪装成保存失败。
    pub history: Option<Vec<HistoryEntry>>,
    pub history_error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    pub state: PanelState,
    pub inventory: Inventory,
    pub orphaned_bindings: Vec<OrphanedBinding>,
    pub history: Vec<HistoryEntry>,
    pub history_error: Option<String>,
    pub profile_path: String,
    pub profile_shell: String,
    pub legacy_zsh_alias_count: usize,
    // 返回实际受管目录，供新建和导入界面显示。
    pub codex_root: String,
    pub claude_root: String,
    pub data_path: String,
    pub pending_recovery: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    pub content: String,
    pub hash: String,
    pub notices: Vec<String>,
}
