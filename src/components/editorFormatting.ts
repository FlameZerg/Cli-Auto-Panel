import type { Kind } from "../types";

let tomlReady: Promise<unknown> | null = null;

// 格式化器仅在点击时按配置类型加载，正文在本地处理，不经过对象序列化。
export async function formatConfig(kind: Kind, content: string): Promise<string> {
  if (kind === "claude") {
    // 先校验严格 JSON，再让 Prettier 排版，避免修改数字精度或接受额外语法。
    JSON.parse(content);
    const [prettier, babel, estree] = await Promise.all([
      import("prettier/standalone"),
      import("prettier/plugins/babel"),
      import("prettier/plugins/estree"),
    ]);
    return prettier.format(content, {
      parser: "json", plugins: [babel, estree],
      tabWidth: 2, useTabs: false, printWidth: 80, endOfLine: "lf",
    });
  }

  const [{ parse }, taplo] = await Promise.all([
    import("smol-toml"),
    import("@wasm-fmt/taplo_fmt/vite"),
  ]);
  // 预校验与后端、Taplo 同用 TOML 1.0，避免不完整配置或新版语法被错误重写。
  parse(content, { integersAsBigInt: "asNeeded" });
  if (!tomlReady) {
    tomlReady = taplo.default().catch((failure) => {
      tomlReady = null;
      throw failure;
    });
  }
  await tomlReady;
  // 仅保留长内容换行所需的排版，不为等号或注释补齐空格，也不折叠已有多行数组。
  return taplo.format(content, {
    indent_string: "  ", column_width: 80,
    align_entries: false, align_comments: false, align_single_comments: false,
    indent_tables: false, indent_entries: false,
    array_auto_expand: true, array_auto_collapse: false,
    reorder_keys: false, reorder_arrays: false, reorder_inline_tables: false,
    trailing_newline: true, crlf: false,
  });
}
