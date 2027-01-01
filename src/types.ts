import type { Language } from "./locales";
import type { Palette, ThemeChoice } from "./theme";

export type Kind = "codex" | "claude";
export type MergePriority = "current" | "template";

// 行号只用于本轮预览，持久化时按完整键段选择来源。
export interface PriorityOverride {
  readonly path: readonly string[];
  readonly priority: MergePriority;
}

export interface FieldLocation {
  path: readonly string[];
  startLine: number;
  endLine: number;
  startColumn: number;
  array: boolean;
}

export interface FieldLocations {
  current: FieldLocation[];
  template: FieldLocation[];
  after: FieldLocation[];
}

export interface MergePreview {
  after: string;
  locations: FieldLocations | null;
  overwrittenPaths: readonly (readonly string[])[];
  priorityOverrides: readonly PriorityOverride[];
}

export interface Template {
  id: string;
  name: string;
  kind: Kind;
  content: string;
  revision: number;
}

export interface Binding {
  configId: string;
  templateId: string;
  // 默认优先级在持久化时省略，兼容已有绑定与历史备份。
  mergePriority?: MergePriority;
  appliedContent: string;
  appliedRevision: number;
  lastHash: string;
  // 当前优先保护本地修改与删除的路径，通用优先重新计算；旧状态中可省略。
  overrides?: string[][];
  priorityOverrides?: readonly PriorityOverride[];
}

export interface ConfigEntry {
  id: string;
  path: string;
  kind: Kind;
  aliases: string[];
  // macOS 从源文件名得到的命令名，实际注册状态由 cli-auto 确定。
  cliAutoCommand?: string;
  hash: string | null;
  error: string | null;
}

export interface OrphanedBinding {
  configId: string;
  templateId: string;
  filename: string | null;
}

// 分组属于产品页签，只组织卡片，不关联通用配置或改变真实目录。
export interface ConfigGroup {
  id: string;
  name: string;
  kind: Kind;
  configIds: string[];
}

// 迁移只接收五项面板偏好，关闭过的诊断等机器相关缓存留在本机。
export interface PanelPreferences {
  theme: ThemeChoice;
  palette: Palette;
  language: Language;
  zoomPercent: number;
  autoSortConfigs: boolean;
}

export interface ImportSummary {
  source: "Windows" | "macOS";
  createdAt: string;
  added: number;
  updated: number;
  reused: number;
  templates: number;
  bindings: number;
  groups: number;
  preferences: PanelPreferences;
}

export interface Bootstrap {
  state: {
    revision: number;
    layoutRevision?: number;
    preferences?: PanelPreferences;
    templates: Template[];
    bindings: Binding[];
    imports: { path: string; kind: Kind }[];
    // 别名配置的自定义显示顺序；缺省表示尚未排序（沿用默认顺序）。
    configOrder?: string[];
    // 旧状态不含此字段时，全部卡片视为未分组。
    configGroups?: ConfigGroup[];
    templateOrder?: string[];
  };
  inventory: { configs: ConfigEntry[]; warnings: { id: string; message: string }[] };
  orphanedBindings: OrphanedBinding[];
  history: { id: string; label: string; createdAt: string; canRestore: boolean; legacy: boolean }[];
  historyError: string | null;
  profilePath: string;
  profileShell: string;
  legacyZshAliasCount: number;
  // 实际受管目录由后端解析，前端不再硬编码盘符或推断用户目录。
  codexRoot: string;
  claudeRoot: string;
  dataPath: string;
  pendingRecovery: boolean;
}

// 保存已成功时仍可能有清理或刷新错误，不能将这些错误引导为重复保存。
export interface CommitOutcome {
  id: string;
  snapshot: Bootstrap | null;
  warnings: string[];
  refreshError: string | null;
}

export interface LayoutOutcome {
  layoutRevision: number;
  preferences: PanelPreferences | null;
  configOrder: string[];
  templateOrder: string[];
  configGroups: ConfigGroup[];
  history: Bootstrap["history"] | null;
  historyError: string | null;
}

export interface Document {
  content: string;
  hash: string;
  // 仅传递警告和错误，禁止加入普通状态、进度或成功消息。
  notices: string[];
}

export interface Preview {
  id: string;
  label: string;
  transfer?: ImportSummary;
  files: { path: string; action: string; before: string; after: string }[];
  priorityChanges: {
    file: string; path: string[]; before: MergePriority | null; after: MergePriority | null;
  }[];
  // 与后端计划共用警告和错误清单，不记录普通操作结果。
  notices: string[];
}

export type Preparation = Preview | { notices: string[] };

export type Change =
  | { type: "saveTemplate"; id: string | null; name: string; kind: Kind; content: string }
  | { type: "deleteTemplate"; id: string }
  // 名称后缀随草稿保存，macOS 的命令由 cli-auto 刷新。
  | {
      type: "saveConfig"; id: string; name: string; content: string;
      templateId: string | null; mergePriority: MergePriority; expectedHash: string;
      priorityOverrides: readonly PriorityOverride[];
    }
  | {
      type: "createAlias"; kind: Kind; name: string; content: string;
      templateId: string | null; mergePriority: MergePriority;
      priorityOverrides: readonly PriorityOverride[];
    }
  | { type: "removeAlias"; name: string }
  | { type: "migrateZshAliases" }
  | { type: "deleteConfig"; id: string; expectedHash: string }
  | { type: "forgetConfig"; id: string }
  | { type: "removeOrphanedBinding"; configId: string; templateId: string }
  | { type: "importConfig"; path: string; kind: Kind }
  | { type: "savePreferences"; preferences: PanelPreferences }
  | { type: "restoreBackup"; id: string }
  | { type: "reorderTemplates"; kind: Kind; order: string[] }
  | { type: "reorderConfigs"; order: string[] }
  | ConfigGroupChange;

// 整包由独立的 prepare_import_all 命令生成计划，预览标记不能作为普通变更提交。
export type PreparedChange = Change | { type: "importAll" };

export type ConfigGroupChange =
  // 分组顺序复用既有数组，只提交当前产品的完整分组排列。
  | { type: "reorderConfigGroups"; kind: Kind; order: string[] }
  | { type: "saveConfigGroup"; id: string | null; name: string; kind: Kind }
  | { type: "deleteConfigGroup"; id: string }
  | { type: "assignConfigGroup"; configId: string; groupId: string | null };

export interface TemplateDraft {
  id: string | null;
  name: string;
  kind: Kind;
  content: string;
}

interface PriorityDraft {
  mergePriority: MergePriority;
  priorityOverrides: readonly PriorityOverride[];
}

export interface BindingDraft extends PriorityDraft {
  templateId: string | null;
  // 同一编辑会话中切回原绑定可找回尚未提交的选择。
  prioritiesByTemplate: ReadonlyMap<string, PriorityDraft>;
}

export interface ConfigDraft extends BindingDraft {
  name: string;
  content: string;
  // 打开时的正文用于识别本次编辑，原文件有解析错误时没有可靠的比较基线。
  originalContent: string | null;
  hash: string;
  notices: string[];
}
