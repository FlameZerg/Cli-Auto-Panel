import { useState } from "react";
import { Modal } from "../../components/Modal";
import { InlineNotice } from "../../components/InlineNotice";
import { CodeDiff, type DiffView } from "./CodeDiff";
import { previewLanguage, type PreviewEditor } from "./previewEditing";
import { fieldLabel } from "../aliases/fieldPriority";
import type { ImportSummary, Preview } from "../../types";
import { paletteNames, useI18n } from "../../theme";

interface Props {
  preview: Preview;
  busy: boolean;
  error: string;
  deleting: boolean;
  migrating: boolean;
  restoring: boolean;
  editor: PreviewEditor | null;
  onEdit: (path: string, content: string) => void;
  onCommit: () => void;
  onClose: () => void;
}

function TransferSummary({ summary }: { summary: ImportSummary }) {
  const { t, language } = useI18n();
  const { source, createdAt, added, updated, reused, templates, bindings, groups, preferences } = summary;
  const date = new Date(createdAt).toLocaleString(language === "zh" ? "zh-CN" : "en");
  return <section className="import-summary">
    <p><strong>{t("来自 {source} · {date}", { source, date })}</strong></p>
    <p>{t("新增 {added} 份，覆盖 {updated} 份，复用 {reused} 份配置文件。", { added, updated, reused })}
      {" "}{t("{templates} 份通用配置 · {bindings} 份绑定 · {groups} 个分组", { templates, bindings, groups })}</p>
    <p>{[t(preferences.theme === "dark" ? "暗色主题" : "浅色主题"), t(paletteNames[preferences.palette]),
      preferences.language === "zh" ? "中文" : "English", `${preferences.zoomPercent}%`,
      t(preferences.autoSortConfigs ? "按文件名自动排序" : "手动排序")].join(" · ")}</p>
    <p className="muted">{t("本机独有的数据会保留。导入将应用包内的绑定、分组、排序和偏好，后续修改前可在“备份与恢复”中撤销。")}</p>
  </section>;
}

export function PreviewDialog({ preview, busy, error, editor, deleting, migrating, restoring, onEdit, onCommit, onClose }: Props) {
  const { t } = useI18n();
  const source = (value: Preview["priorityChanges"][number]["before"]) =>
    value ? t(value === "current" ? "使用当前配置" : "使用通用配置") : t("跟随文件优先级");
  // 一次切换统一作用于全部变更文件，默认双栏，不改变预览内容或提交计划。
  const [view, setView] = useState<DiffView>("split");
  // 整包导入及撤销都按需展示一份只读差异，避免一次创建全部编辑器。
  const [fileIndex, setFileIndex] = useState(0);
  const { transfer, files } = preview;
  const browseFiles = !!transfer || restoring;
  const visibleFiles = browseFiles ? files.slice(fileIndex, fileIndex + 1) : files;
  const confirm = transfer ? "确认导入" : restoring ? "恢复此操作"
    : migrating ? "确认迁移" : deleting ? "确认删除" : "保存并同步";
  // 编辑值归属当前预览，切换视图时仍保留右侧草稿。
  const [edited, setEdited] = useState<{ id: string; path: string; content: string } | null>(null);
  return (
    <Modal wide title={transfer ? t("导入全部数据") : preview.label} onClose={() => !busy && onClose()} footer={
      <><button autoFocus={browseFiles} disabled={busy} onClick={onClose}>{t(browseFiles ? "取消" : "返回编辑")}</button>
        <button className={deleting ? "danger" : "primary"} disabled={busy} onClick={onCommit}>
          {t(busy ? "正在提交…" : confirm)}
        </button></>
    }>
      {transfer && <TransferSummary summary={transfer} />}
      {migrating && <p>{t("迁移将移除旧版面板函数并保留配置源。请先补齐依赖默认 config.toml 的设置。迁移后自动注册命令，请新开终端使用。")}</p>}
      <InlineNotice messages={preview.notices} />
      <InlineNotice messages={[error]} tone="error" />
      {/* 规则属于绑定元数据，单独列出文件、完整字段及来源变化。 */}
      {preview.priorityChanges.length > 0 && <section className="priority-changes">
        <h3>{t("字段优先级变更")}</h3>
        <ul>{preview.priorityChanges.map(({ file, path, before, after }) =>
          <li key={JSON.stringify([file, path])}>
            <span>{file}</span><code>{fieldLabel(path)}</code>
            <span>{source(before)} → {source(after)}</span>
          </li>)}</ul>
      </section>}
      {files.length > 0 && <div className={browseFiles ? "diff-view-toggle browse-files" : "diff-view-toggle"} role="group" aria-label={t("差异显示方式")}>
        {browseFiles && files.length > 1 && <label className="import-file">{t("查看文件差异")}
          <select value={fileIndex} onChange={(event) => setFileIndex(Number(event.target.value))}>
            {files.map((file, index) => <option key={file.path} value={index}>{file.path}</option>)}
          </select>
        </label>}
        <button aria-pressed={view === "split"} onClick={() => setView("split")}>{t("双栏差异")}</button>
        <button aria-pressed={view === "unified"} onClick={() => setView("unified")}>{t("单栏差异")}</button>
      </div>}
      {!files.length && !preview.priorityChanges.length &&
        <p className="empty-small">{t("此操作仅修改面板元数据，没有配置文件内容变更。")}</p>}
      {/* 普通批量同步仍保留全部文件，由弹窗正文纵向滚动。 */}
      {visibleFiles.length > 0 && <div className={`preview-files ${visibleFiles.length === 1 ? "single-file" : ""}`}>
        {visibleFiles.map((file) => <CodeDiff key={file.path} before={file.before}
          after={edited?.id === preview.id && edited.path === file.path ? edited.content : file.after}
          label={file.path} action={file.action} view={view}
          kind={editor?.path === file.path ? editor.kind : previewLanguage(file.path)}
          readOnly={busy || editor?.path !== file.path}
          onChange={editor?.path === file.path ? (content) => {
            setEdited({ id: preview.id, path: file.path, content });
            onEdit(file.path, content);
          } : undefined} />)}
      </div>}
    </Modal>
  );
}
