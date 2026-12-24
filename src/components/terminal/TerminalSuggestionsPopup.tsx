import type { CSSProperties, RefObject } from "react";
import type { ShellSuggestionItem } from "../../lib/shellSuggestions";
import { writeTerminalPrefs } from "../../lib/terminalPrefs";

export type SuggestionEntry = ShellSuggestionItem | { value: string; source: "dynamic" };

export function TerminalSuggestionsPopup({
  suggestionRef,
  suggestionsId,
  suggestionEntries,
  suggestionPosition,
  command,
  selected,
  onAccept,
}: {
  suggestionRef: RefObject<HTMLDivElement | null>;
  suggestionsId: string;
  suggestionEntries: SuggestionEntry[];
  suggestionPosition: CSSProperties | null;
  command: string | null;
  selected: number;
  onAccept: (value: string) => void;
}) {
  if (suggestionEntries.length === 0) return null;
  return (
    <div
      ref={suggestionRef}
      className="absolute z-20 w-96 max-w-[calc(100%-1rem)] overflow-y-auto rounded-lg border border-white/[0.12] bg-panel/95 py-1 font-mono text-xs shadow-2xl backdrop-blur-md"
      style={suggestionPosition ?? { visibility: "hidden" }}
    >
      <div id={suggestionsId} role="listbox" aria-label="Shell 命令候选">
        {suggestionEntries.map((item, i) => {
          const prefixLen = command && item.value.startsWith(command) ? command.length : 0;
          const srcLabel =
            item.source === "history"
              ? "历史"
              : item.source === "snippet"
                ? "常用"
                : item.source === "dynamic"
                  ? "补全"
                  : "内置";
          return (
            <button
              key={item.value}
              id={`${suggestionsId}-${i}`}
              type="button"
              role="option"
              aria-label={item.value}
              aria-selected={selected === i}
              className={`flex w-full items-center justify-between gap-2 px-3 py-1.5 text-left transition-colors ${selected === i ? "bg-white/[0.1] text-white" : "text-neutral-300 hover:bg-white/[0.05]"}`}
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => onAccept(item.value)}
            >
              <span className="min-w-0 truncate">
                <span className="text-weak">{item.value.slice(0, prefixLen)}</span>
                <span className={selected === i ? "text-white font-medium" : "text-neutral-100"}>
                  {item.value.slice(prefixLen)}
                </span>
              </span>
              <span
                aria-hidden="true"
                className="shrink-0 rounded bg-white/[0.06] px-1.5 py-0.5 font-sans text-[10px] text-weak"
              >
                {srcLabel}
              </span>
            </button>
          );
        })}
      </div>
      <div className="mt-0.5 flex items-center justify-between gap-2 border-t border-white/[0.08] px-3 pt-1.5 pb-0.5 font-sans text-[10px] text-weak">
        <span>↑ 原生历史 · ↓ 选择 · → / Tab 采纳 · Esc</span>
        <button
          type="button"
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => writeTerminalPrefs({ shellSuggestions: false })}
          className="text-weak hover:text-neutral-200 hover:underline"
          title="关闭命令提示（可在设置 → 终端外观中重新开启）"
        >
          停用提示
        </button>
      </div>
    </div>
  );
}
