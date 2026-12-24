import { useEffect, useId, useState } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { ArrowUpRight, ThumbsDown, ThumbsUp } from "lucide-react";
import { ConchLogo } from "../ConchLogo";
import type { SummaryFeedback } from "../../lib/agentContext";
import { addMemory } from "../../lib/agentMemory";
import { dispatchConchDeepLink, parseConchDeepLink } from "../../lib/deepLinks";
import { useI18n } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";

interface Props {
  /** Markdown 原文（summary 条目或 thinking 期的 streamText） */
  text: string;
  /** 流式渲染中：尾部追加闪烁光标 */
  streaming?: boolean;
  /** 行内 code 点击 → 填入输入框（建议命令） */
  onSuggest?: (cmd: string) => void;
  /** 已完成回复可点赞/点踩；再次点击同一按钮会取消。 */
  feedback?: SummaryFeedback;
  feedbackReason?: string;
  onFeedback?: (value: SummaryFeedback, reason?: string) => void;
}

// 手写最小 prose-invert：表头蓝、行内 code 绿底可点击
export function SummaryBlock({ text, streaming, onSuggest, feedback, feedbackReason, onFeedback }: Props) {
  const { t } = useI18n();
  const feedbackHintId = useId();
  const [reason, setReason] = useState(feedbackReason ?? "");
  const [editing, setEditing] = useState(false);
  useEffect(() => setReason(feedbackReason ?? ""), [feedbackReason]);
  return (
    <div className="rounded-2xl border border-edge bg-panel/80 p-4 text-[13px] leading-relaxed text-neutral-300 shadow-2xs [&_blockquote]:border-l-2 [&_blockquote]:border-edge [&_blockquote]:pl-3 [&_blockquote]:text-neutral-400 [&_h1]:mb-1.5 [&_h1]:mt-2 [&_h1]:text-sm [&_h1]:font-semibold [&_h1]:text-neutral-100 [&_h2]:mb-1.5 [&_h2]:mt-2 [&_h2]:text-sm [&_h2]:font-semibold [&_h2]:text-neutral-100 [&_h3]:mb-1.5 [&_h3]:mt-1 [&_h3]:text-[13px] [&_h3]:font-semibold [&_h3]:text-neutral-100 [&_hr]:border-edge [&_li]:my-1 [&_ol]:my-1.5 [&_ol]:list-decimal [&_ol]:pl-5 [&_p]:my-1.5 [&_strong]:font-semibold [&_strong]:text-neutral-100 [&_table]:my-2 [&_table]:w-full [&_table]:border-collapse [&_table]:text-xs [&_ul]:my-1.5 [&_ul]:list-disc [&_ul]:pl-5">
      <div className="mb-2.5 flex items-center gap-2 border-b border-edge/60 pb-2 text-xs font-medium text-neutral-100">
        <ConchLogo size={15} className="text-accent" />
        <span>Conch</span>
        <span className="ml-auto rounded-full bg-bg/70 px-2 py-0.5 text-[10px] font-normal text-weak">
          诊断小结
        </span>
      </div>
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        components={{
          // Model/remote text must not silently load third-party tracking images.
          img() {
            return null;
          },
          a({ children, href }) {
            const deepLink = parseConchDeepLink(href);
            if (deepLink) {
              return (
                <button
                  type="button"
                  onClick={() => dispatchConchDeepLink(deepLink)}
                  title={href}
                  className="inline-flex items-center gap-0.5 rounded border border-accent/35 bg-accent/10 px-1.5 py-0.5 font-mono text-xs text-accent hover:bg-accent/20"
                >
                  <span>{children}</span>
                  <ArrowUpRight size={11} aria-hidden="true" />
                </button>
              );
            }
            return (
              <a href={href} target="_blank" rel="noreferrer" className="text-accent underline">
                {children}
              </a>
            );
          },
          pre({ children }) {
            return (
              <pre className="my-2 overflow-x-auto rounded bg-bg p-3 font-mono text-xs text-neutral-300">
                {children}
              </pre>
            );
          },
          code({ className, children }) {
            const s = String(children ?? "").replace(/\n$/, "");
            if (className?.includes("language-")) {
              return <code className="font-mono text-xs text-neutral-200">{s}</code>;
            }
            return (
              <code
                onClick={onSuggest ? () => onSuggest(s) : undefined}
                title={onSuggest ? "点击填入输入框" : undefined}
                className={`rounded bg-ok/10 px-1.5 py-0.5 font-mono text-xs text-ok ${onSuggest ? "cursor-pointer hover:bg-ok/20" : ""}`}
              >
                {s}
              </code>
            );
          },
          thead({ children }) {
            return <thead className="bg-raised/60">{children}</thead>;
          },
          th({ children }) {
            return (
              <th className="border border-edge px-2 py-1 text-left font-medium text-accent">{children}</th>
            );
          },
          td({ children }) {
            return <td className="border border-edge px-2 py-1 align-top">{children}</td>;
          },
        }}
      >
        {text}
      </ReactMarkdown>
      {streaming && <span className="animate-pulse text-accent">▍</span>}
      {!streaming && onFeedback && (
        <div className="mt-2 flex items-center gap-1" aria-label="评价本次回复">
          <button
            type="button"
            aria-label="赞"
            aria-pressed={feedback === "up"}
            title="这条回复有帮助"
            onClick={() => onFeedback("up")}
            className={`rounded p-1.5 transition-colors ${
              feedback === "up"
                ? "bg-ok/15 text-ok"
                : "text-neutral-500 hover:bg-bg/70 hover:text-neutral-200"
            }`}
          >
            <ThumbsUp size={14} strokeWidth={1.8} />
          </button>
          <button
            type="button"
            aria-label="踩"
            aria-pressed={feedback === "down"}
            title="这条回复需要改进"
            onClick={() => onFeedback("down")}
            className={`rounded p-1.5 transition-colors ${
              feedback === "down"
                ? "bg-danger/15 text-danger"
                : "text-neutral-500 hover:bg-bg/70 hover:text-neutral-200"
            }`}
          >
            <ThumbsDown size={14} strokeWidth={1.8} />
          </button>
          {feedback && (
            <button
              className="ml-1 text-[11px] text-weak hover:text-accent"
              onClick={() => setEditing(!editing)}
            >
              {feedbackReason ? "修改反馈原因" : "补充反馈原因"}
            </button>
          )}
          {feedback === "down" && feedbackReason && (
            <button
              type="button"
              className="ml-1 text-[11px] text-accent hover:underline"
              onClick={() =>
                void addMemory({ kind: "preference", title: "用户反馈偏好", content: feedbackReason }).then(
                  () => useToastStore.getState().push("success", "已转为长期偏好，跨会话生效"),
                )
              }
            >
              转为长期偏好
            </button>
          )}
          <button
            type="button"
            className="ml-auto text-[11px] text-weak hover:text-accent"
            onClick={() =>
              void addMemory({
                kind: "playbook",
                title:
                  text
                    .split("\n")[0]
                    .replace(/^#+\s*/, "")
                    .slice(0, 60) || "排障流程",
                content: text.slice(0, 3500),
              }).then(() =>
                useToastStore.getState().push("success", "已存为经验流程，可在设置 → 记忆管理查看"),
              )
            }
          >
            存为经验流程
          </button>
        </div>
      )}
      {!streaming && feedback && onFeedback && editing && (
        <form
          className="mt-2 space-y-2"
          onSubmit={(e) => {
            e.preventDefault();
            onFeedback(feedback, reason);
            setEditing(false);
          }}
        >
          <label className="block text-xs">
            反馈原因（可选）
            <textarea
              aria-label="反馈原因"
              aria-describedby={feedbackHintId}
              maxLength={500}
              value={reason}
              onChange={(e) => setReason(e.target.value)}
              className="mt-1 w-full rounded border border-edge bg-bg p-2"
            />
          </label>
          <p id={feedbackHintId} className="text-[11px] text-weak">
            {t("agent.feedbackUsage")}
          </p>
          <button className="rounded border border-edge px-2 py-1 text-xs">保存原因</button>{" "}
          <button type="button" className="text-xs text-weak" onClick={() => setEditing(false)}>
            取消
          </button>
        </form>
      )}
    </div>
  );
}
