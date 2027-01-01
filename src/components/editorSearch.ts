import { EditorState, Prec, type Extension } from "@codemirror/state";
import { closeSearchPanel, openSearchPanel, search, searchPanelOpen, SearchQuery, setSearchQuery } from "@codemirror/search";
import { EditorView, keymap, ViewPlugin } from "@codemirror/view";

// 原输入列为 100px，统一加宽 30%，避免查找与替换框或响应式布局的宽度不一致。
const searchInputWidth = "130px";

// 使用内置词条接口，统一翻译搜索控件、替换数量和屏幕阅读器提示。
export const searchPhrases = {
  "Find": "查找",
  "Replace": "替换",
  "next": "下一个",
  "previous": "上一个",
  "all": "选中全部",
  "match case": "区分大小写",
  "regexp": "正则表达式",
  "by word": "全字匹配",
  "replace": "替换",
  "replace all": "全部替换",
  "close": "关闭",
  "current match": "当前匹配",
  "replaced $ matches": "已替换 $ 处",
  "Replaced 1 match": "已替换 1 处",
  "replaced match on line $": "已替换第 $ 行的匹配",
  "on line": "所在行",
  "Go to line": "跳转到行",
  "go": "跳转",
};

// 内置搜索面板仅在创建时读取词条；语言变化时重建面板，不重建编辑器或改动正文。
export function refreshSearchLanguage(view: EditorView) {
  if (!searchPanelOpen(view.state)) return;
  const active = view.dom.ownerDocument.activeElement;
  const focusedField = active instanceof HTMLElement && view.dom.contains(active)
    && active.closest(".cm-panel.cm-search") ? active : null;
  const fieldName = focusedField?.getAttribute("name") ?? null;
  const range = active instanceof HTMLInputElement && active.selectionStart !== null
    ? { start: active.selectionStart, end: active.selectionEnd } : null;
  closeSearchPanel(view);
  openSearchPanel(view);
  // 切换语言通常来自侧栏，刷新搜索词条不能把键盘焦点抢回编辑器。
  if (fieldName) {
    const field = Array.from(view.dom.querySelectorAll<HTMLElement>(".cm-panel.cm-search [name]"))
      .find((element) => element.getAttribute("name") === fieldName);
    field?.focus({ preventScroll: true });
    if (range && field instanceof HTMLInputElement) field.setSelectionRange(range.start, range.end);
  } else if (active instanceof HTMLElement && active.isConnected) {
    active.focus({ preventScroll: true });
  }
}

// 内置替换事务已经统计了精确命中数。相邻删除可合并为一次文档变更，不能按变更段计数。
const replacementCount = ViewPlugin.define((view) => {
  const count = view.dom.ownerDocument.createElement("span");
  count.className = "cm-replacement-count";
  // CodeMirror 本身已向读屏软件播报替换结果，旁边只补可见文本。
  function display(message: string) {
    const panel = view.dom.querySelector(".cm-panel.cm-search");
    if (!panel?.querySelector('button[name="replaceAll"]')) return;
    if (count.parentNode !== panel) panel.append(count);
    // 内置全部替换固定使用复数词条，单个命中与单次替换共用单数文案。
    count.textContent = message === view.state.phrase("replaced $ matches", 1)
      ? view.state.phrase("Replaced 1 match") : message.charAt(0).toUpperCase() + message.slice(1);
  }
  // 输入变化时立即清掉旧数量。无匹配时内置命令不派发事务，先显示零处。
  function begin(event: Event) {
    const target = event.target;
    if (!(target instanceof Element) || !target.closest(".cm-panel.cm-search")) return;
    if (event.type === "input") { count.remove(); return; }
    const button = event.type === "click" && target.closest('button[name="replace"], button[name="replaceAll"]');
    const enter = event instanceof KeyboardEvent && event.key === "Enter" && target.matches('input[name="replace"]');
    if (button || enter) display(view.state.phrase("replaced $ matches", 0));
  }
  view.dom.addEventListener("click", begin, true);
  view.dom.addEventListener("keydown", begin, true);
  view.dom.addEventListener("input", begin, true);
  return {
    update(update) {
      // 关闭或切换语言时松开旧面板，重新打开后只展示本轮替换结果。
      if (!searchPanelOpen(update.state)) { count.remove(); return; }
      for (const tr of update.transactions) {
        if (tr.isUserEvent("input.replace.all")) {
          const report = tr.effects.find((effect) => effect.is(EditorView.announce));
          if (report?.is(EditorView.announce)) display(report.value.replace(/\.$/, ""));
        } else if (tr.isUserEvent("input.replace") && tr.docChanged) {
          display(tr.state.phrase("Replaced 1 match"));
        } else if (tr.docChanged || tr.effects.some((effect) => effect.is(setSearchQuery))) {
          count.remove();
        }
      }
    },
    destroy() {
      view.dom.removeEventListener("click", begin, true);
      view.dom.removeEventListener("keydown", begin, true);
      view.dom.removeEventListener("input", begin, true);
      count.remove();
    },
  };
});

export const editorSearch: Extension = [
  search({ literal: true }),
  replacementCount,
  // 覆盖 basicSetup 的只开启行为，正文和面板内输入框均使用同一个开关命令。
  Prec.highest(keymap.of([{
    key: "Mod-f",
    run: (view) => searchPanelOpen(view.state) ? closeSearchPanel(view) : openSearchPanel(view),
    scope: "editor search-panel",
    preventDefault: true,
    stopPropagation: true,
  }])),
  // 控件固定 20px 高，输入列限制最大宽度；查找、替换仍分行并适配窄容器。
  EditorView.theme({
    ".cm-panels": {
      backgroundColor: "var(--bg-column)", color: "var(--text)", borderBottom: "1px solid var(--line)",
      containerType: "inline-size", containerName: "editor-search",
    },
    ".cm-panel.cm-search": {
      display: "grid", gridTemplateColumns: `minmax(0, ${searchInputWidth}) repeat(6, max-content)`,
      alignItems: "center", justifyContent: "start", gap: "clamp(2px, .2vw, 4px)",
      padding: "clamp(3px, .3vw, 5px) 28px clamp(3px, .3vw, 5px) clamp(3px, .3vw, 5px)",
      fontSize: "clamp(11px, .8vw, 12px)", lineHeight: "1.35",
    },
    ".cm-panel.cm-search input, .cm-panel.cm-search button, .cm-panel.cm-search label": { margin: "0" },
    ".cm-panel.cm-search .cm-textfield, .cm-panel.cm-search .cm-button": {
      background: "var(--bg-input)", color: "var(--text-input)", border: "1px solid var(--border-control)",
      borderRadius: "4px", font: "inherit", height: "20px", minHeight: "20px",
      lineHeight: "16px", boxSizing: "border-box",
    },
    ".cm-panel.cm-search .cm-textfield": {
      width: "100%", maxWidth: searchInputWidth, minWidth: "0", padding: "1px 6px",
    },
    // 按钮填满内容列，消除列内留白；查找和替换按钮之间的距离统一由 gap 控制。
    ".cm-panel.cm-search .cm-button": {
      gridRow: "1", justifySelf: "stretch", padding: "1px 6px", whiteSpace: "nowrap",
    },
    // 明确定位两行，不再依赖 br 在 Flex 布局中的换行行为。
    ".cm-panel.cm-search br": { display: "none" },
    ".cm-panel.cm-search input[name=search]": { gridRow: "1", gridColumn: "1" },
    ".cm-panel.cm-search input[name=replace]": { gridRow: "2", gridColumn: "1" },
    ".cm-panel.cm-search button[name=replace]": { gridRow: "2", gridColumn: "2" },
    ".cm-panel.cm-search button[name=replaceAll]": {
      gridRow: "2", gridColumn: "3", justifySelf: "start",
    },
    ".cm-panel.cm-search .cm-replacement-count": {
      gridRow: "2", gridColumn: "4 / -1", color: "var(--muted)", overflowWrap: "anywhere",
      marginInlineStart: "4px", fontVariantNumeric: "tabular-nums",
    },
    ".cm-panel.cm-search label": {
      display: "inline-flex", flexDirection: "row", alignItems: "center", gap: "3px",
      gridRow: "1", justifySelf: "start", color: "var(--muted)", fontSize: "inherit", whiteSpace: "nowrap",
    },
    ".cm-panel.cm-search input[type=checkbox]": {
      width: "12px", height: "12px", padding: "0", borderRadius: "0", flexShrink: "0",
    },
    // 关闭按钮有独立空间，不被换行后的查找或替换控件遮挡。
    ".cm-panel.cm-search button[name=close]": {
      top: "3px", right: "3px", width: "20px", height: "20px", padding: "0", fontSize: "14px",
      color: "var(--text)", lineHeight: "1",
    },
    // 输入列增加 30px 后同步提前换行；双栏中替换框和替换按钮仍保持独立行。
    "@container editor-search (max-width: 630px)": {
      ".cm-panel.cm-search": { gridTemplateColumns: `minmax(0, ${searchInputWidth}) repeat(3, max-content)` },
      ".cm-panel.cm-search label": { gridRow: "2" },
      ".cm-panel.cm-search input[name=replace]": { gridRow: "3" },
      ".cm-panel.cm-search button[name=replace], .cm-panel.cm-search button[name=replaceAll]": { gridRow: "3" },
      ".cm-panel.cm-search .cm-replacement-count": { gridRow: "3", gridColumn: "4" },
    },
    // 更窄时每个输入框独占一行，操作按钮紧跟其下，查找和替换区域不会交叉混排。
    "@container editor-search (max-width: 350px)": {
      ".cm-panel.cm-search": { gridTemplateColumns: "repeat(3, max-content)" },
      ".cm-panel.cm-search input[name=search]": { gridColumn: "1 / -1" },
      ".cm-panel.cm-search button[name=next], .cm-panel.cm-search button[name=prev], .cm-panel.cm-search button[name=select]": { gridRow: "2" },
      ".cm-panel.cm-search label": { gridRow: "3" },
      ".cm-panel.cm-search input[name=replace]": { gridRow: "4", gridColumn: "1 / -1" },
      ".cm-panel.cm-search button[name=replace]": { gridRow: "5", gridColumn: "1" },
      ".cm-panel.cm-search button[name=replaceAll]": { gridRow: "5", gridColumn: "2 / span 2" },
      ".cm-panel.cm-search .cm-replacement-count": { gridRow: "6", gridColumn: "1 / -1", marginInlineStart: "0" },
    },
  }),
  // 内置面板更新查询时会丢失 literal；在同一事务末尾补齐，避免路径被再次转义。
  // 只调整搜索状态，不修改正文；主动开启正则时沿用原生正则及替换转义规则。
  EditorState.transactionExtender.of((transaction) => {
    for (let index = transaction.effects.length - 1; index >= 0; index -= 1) {
      const effect = transaction.effects[index];
      if (!effect.is(setSearchQuery)) continue;
      const query = effect.value;
      const literal = !query.regexp;
      return query.literal === literal ? null : {
        effects: setSearchQuery.of(new SearchQuery({ ...query, literal })),
      };
    }
    return null;
  }),
];
