import type { ReactNode } from "react";

// 仅展示警告和错误，禁止记录普通状态、进度或成功等不重要的消息；保留诊断换行并逐项展示。
export function InlineNotice({ messages, tone = "warning", actions }: {
  messages: (string | null | undefined)[];
  tone?: "warning" | "error";
  actions?: ReactNode;
}) {
  const items = [...new Set(messages.map((message) => message?.trim() ?? "").filter(Boolean))];
  if (!items.length) return null;
  return <div className={`inline-notice inline-notice-${tone}`} role={tone === "error" ? "alert" : "status"}>
    {items.length === 1 ? <span className="inline-notice-text">{items[0]}</span>
      : <ul className="inline-notice-text">{items.map((item) => <li key={item}>{item}</li>)}</ul>}
    {actions}
  </div>;
}
