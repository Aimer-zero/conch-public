import { useEffect, useMemo, useRef, useState } from "react";
import { CornerDownLeft, Search } from "lucide-react";
import { fuzzyMatchCommands } from "../../lib/snippetTemplate";
import { useDialog } from "../../lib/useDialog";

interface Props {
  history: string[];
  onInsert: (command: string, execute: boolean) => void;
  onClose: () => void;
}

export function TerminalHistorySearch({ history, onInsert, onClose }: Props) {
  const dialogRef = useDialog(onClose);
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const itemRefs = useRef<(HTMLDivElement | null)[]>([]);

  const hits = useMemo(() => fuzzyMatchCommands(history, query, 50), [history, query]);

  useEffect(() => {
    setSelected(0);
  }, [query]);

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  useEffect(() => {
    itemRefs.current[selected]?.scrollIntoView?.({ block: "nearest" });
  }, [selected, hits.length]);

  const choose = (execute: boolean) => {
    const hit = hits[selected];
    if (!hit) return;
    onInsert(hit.command, execute);
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/55 px-4 pt-[14vh] backdrop-blur-[2px]"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label="模糊搜索命令历史"
        tabIndex={-1}
        className="w-full max-w-xl overflow-hidden rounded-xl border border-white/[0.12] bg-panel shadow-2xl"
      >
        <div className="flex items-center gap-2 border-b border-edge px-3.5 py-2.5">
          <Search size={14} className="shrink-0 text-weak" aria-hidden="true" />
          <input
            ref={inputRef}
            aria-label="搜索命令历史关键词"
            value={query}
            onChange={(e) => setQuery(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.nativeEvent.isComposing || e.keyCode === 229) return;
              if (e.key === "ArrowDown") {
                e.preventDefault();
                setSelected((i) => (hits.length ? (i + 1) % hits.length : 0));
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                setSelected((i) => (hits.length ? (i - 1 + hits.length) % hits.length : 0));
              } else if (e.key === "Enter") {
                e.preventDefault();
                choose(true);
              } else if (e.key === "Tab") {
                e.preventDefault();
                choose(false);
              }
            }}
            placeholder="输入多关键词模糊搜索历史命令（如 docker logs nginx）…"
            className="min-w-0 flex-1 bg-transparent font-mono text-xs text-neutral-100 outline-none placeholder:text-weak"
          />
          <kbd className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
            Ctrl+R
          </kbd>
        </div>

        <div className="max-h-72 overflow-y-auto py-1" role="listbox" aria-label="匹配的历史命令">
          {hits.length === 0 ? (
            <p className="py-8 text-center text-xs text-weak">
              {history.length === 0 ? "当前会话还没有命令历史记录" : "没有匹配的历史命令"}
            </p>
          ) : (
            hits.map((hit, idx) => (
              <div
                key={`${hit.command}-${idx}`}
                ref={(el) => {
                  itemRefs.current[idx] = el;
                }}
                role="option"
                aria-selected={idx === selected}
                onMouseEnter={() => setSelected(idx)}
                className={`flex w-full items-center justify-between gap-2 px-3.5 py-1.5 font-mono text-xs transition-colors ${
                  idx === selected ? "bg-white/[0.1] text-white" : "text-neutral-300 hover:bg-white/[0.05]"
                }`}
              >
                <button
                  type="button"
                  onClick={() => onInsert(hit.command, false)}
                  className="min-w-0 flex-1 truncate py-0.5 text-left"
                  title="点击填入命令（不自动回车）"
                >
                  {hit.command}
                </button>
                {idx === selected && (
                  <button
                    type="button"
                    onClick={() => onInsert(hit.command, true)}
                    className="inline-flex shrink-0 items-center gap-1 rounded border border-accent/40 bg-accent/15 px-1.5 py-0.5 text-[10px] text-accent hover:bg-accent/25"
                    title="立即填入并回车执行"
                  >
                    <CornerDownLeft size={11} aria-hidden="true" />
                    执行
                  </button>
                )}
              </div>
            ))
          )}
        </div>

        <div className="flex items-center justify-between border-t border-edge bg-[#0c0c0f] px-3.5 py-2 text-[10.5px] text-weak">
          <span>↑↓ 选择 · Enter 立即执行 · 点击/Tab 仅填入 · Esc 关闭</span>
          <span className="font-mono">
            {hits.length} / {history.length}
          </span>
        </div>
      </div>
    </div>
  );
}
