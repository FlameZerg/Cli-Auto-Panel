import { invoke } from "@tauri-apps/api/core";
import type { Bootstrap, Change, CommitOutcome, Document, Kind, LayoutOutcome, MergePreview, MergePriority, PanelPreferences, Preparation, PriorityOverride } from "./types";

let pendingBootstrap: Promise<Bootstrap> | null = null;
function bootstrap(): Promise<Bootstrap> {
  // 仅合并进行中的读取，完成即释放；刷新不复用上一次扫描快照。
  if (!pendingBootstrap) {
    const request: Promise<Bootstrap> = invoke<Bootstrap>("bootstrap").finally(() => {
      if (pendingBootstrap === request) pendingBootstrap = null;
    });
    pendingBootstrap = request;
  }
  return pendingBootstrap;
}
async function write<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  // 写入前后的读取必须分代，不能让写后刷新接收到写前仍在途的旧快照。
  pendingBootstrap = null;
  try { return await invoke<T>(command, args); }
  finally { pendingBootstrap = null; }
}

// 文件路径由桌面端对话框提供，整包数据始终在后端读取和校验。
function transferRequest(state: Bootstrap["state"], preferences: PanelPreferences) {
  return { request: { expectedRevision: state.revision, expectedLayoutRevision: state.layoutRevision ?? 0, preferences } };
}

// 集中定义前后端共用的配置操作协议。
export const api = {
  bootstrap,
  // 手动刷新可能更新 cli-auto 命令，需与只读扫描分开。
  refresh: () => write<Bootstrap>("refresh_inventory"),
  exportAll: (state: Bootstrap["state"], preferences: PanelPreferences) =>
    invoke<string | null>("export_all", transferRequest(state, preferences)),
  prepareImportAll: (state: Bootstrap["state"], preferences: PanelPreferences) =>
    invoke<Preparation | null>("prepare_import_all", transferRequest(state, preferences)),
  discardPreview: (id: string) => invoke<void>("discard_preview", { id }),
  readConfig: (id: string) => invoke<Document>("read_config", { id }),
  // 草稿级预览显式传递优先级，和保存采用同一规则，只读运算、不落盘。
  previewMerge: (kind: Kind, content: string, template: string | null, mergePriority: MergePriority,
    configId: string | null, templateId: string | null,
    priorityOverrides: readonly PriorityOverride[], originalContent: string | null) =>
    invoke<MergePreview>("preview_merge", {
      kind, content, template, configId, templateId, mergePriority, priorityOverrides, originalContent,
    }),
  prepare: (expectedRevision: number, change: Change, expectedLayoutRevision: number) =>
    invoke<Preparation>("prepare_change", { request: { expectedRevision, expectedLayoutRevision, change } }),
  // 布局直接保存到小份数据库状态，不生成配置备份或占用预览计划。
  updateLayout: (expectedRevision: number, expectedLayoutRevision: number, change: Change) =>
    write<LayoutOutcome>("update_layout", { request: { expectedRevision, expectedLayoutRevision, change } }),
  commit: (id: string) => write<CommitOutcome>("commit_change", { id }),
  recover: () => write<Bootstrap>("recover_pending"),
};
