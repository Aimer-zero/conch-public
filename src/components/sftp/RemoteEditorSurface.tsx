import { useI18n } from "../../lib/i18n";
import { Fragment, useEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import { ChevronDown, ChevronUp, X } from "lucide-react";
import { tokenizeConfigLine, type ConfigLang, type HighlightToken } from "../../lib/syntaxHighlight";
import { RAINBOW_BRACKET_COLORS, RAINBOW_BRACKETS_EVENT } from "../../lib/terminalDecorations";
import { readTerminalPrefs, TERMINAL_PREFS_EVENT, type TerminalPrefs } from "../../lib/terminalPrefs";
import { CodeEditor, supportsRichCodeEditor } from "../editor/CodeEditor";

export const REMOTE_EDITOR_HIGHLIGHT_LINE_LIMIT = 3000;

const button = "rounded border border-edge px-2 py-1 text-xs hover:bg-raised disabled:opacity-40";

export interface FindMatch {
  start: number;
  end: number;
  line: number;
}

export function findMatchesInText(text: string, query: string, caseSensitive: boolean): FindMatch[] {
  if (!query) return [];
  const haystack = caseSensitive ? text : text.toLowerCase();
  const needle = caseSensitive ? query : query.toLowerCase();
  const out: FindMatch[] = [];
  let line = 0;
  let lastIdx = 0;
  let pos = 0;
  while (pos <= haystack.length - needle.length) {
    const hit = haystack.indexOf(needle, pos);
    if (hit < 0) break;
    for (let i = lastIdx; i < hit; i++) {
      if (text.charCodeAt(i) === 10) line++;
    }
    lastIdx = hit;
    out.push({ start: hit, end: hit + needle.length, line });
    pos = hit + Math.max(1, needle.length);
    if (out.length >= 2000) break;
  }
  return out;
}

function renderTokenText(
  text: string,
  cls: string,
  baseKey: number,
  rainbowDepth?: { value: number },
): ReactNode {
  if (!rainbowDepth || !/[()[\]{}]/.test(text)) {
    return (
      <span key={baseKey} className={cls || undefined}>
        {text}
      </span>
    );
  }
  const parts: ReactNode[] = [];
  let buf = "";
  let sub = 0;
  const flush = () => {
    if (!buf) return;
    parts.push(
      <span key={`${baseKey}-${sub++}`} className={cls || undefined}>
        {buf}
      </span>,
    );
    buf = "";
  };
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (ch === "(" || ch === "[" || ch === "{") {
      flush();
      const color = RAINBOW_BRACKET_COLORS[rainbowDepth.value % RAINBOW_BRACKET_COLORS.length];
      rainbowDepth.value++;
      parts.push(
        <span key={`${baseKey}-${sub++}`} style={{ color }}>
          {ch}
        </span>,
      );
    } else if (ch === ")" || ch === "]" || ch === "}") {
      flush();
      rainbowDepth.value = Math.max(0, rainbowDepth.value - 1);
      const color = RAINBOW_BRACKET_COLORS[rainbowDepth.value % RAINBOW_BRACKET_COLORS.length];
      parts.push(
        <span key={`${baseKey}-${sub++}`} style={{ color }}>
          {ch}
        </span>,
      );
    } else {
      buf += ch;
    }
  }
  flush();
  return <Fragment key={baseKey}>{parts}</Fragment>;
}

export function renderLineWithHighlights(
  line: string,
  preTokenized: HighlightToken[] | null,
  lineStart: number,
  matches: FindMatch[],
  activeMatchIdx: number,
  rainbowDepth?: { value: number },
): ReactNode {
  const tokens = preTokenized ?? [{ kind: "plain" as const, cls: "", text: line }];

  const lineEnd = lineStart + line.length;
  const lineHits: Array<{ localStart: number; localEnd: number; active: boolean }> = [];
  for (let i = 0; i < matches.length; i++) {
    const m = matches[i];
    if (m.end <= lineStart) continue;
    if (m.start >= lineEnd) break;
    lineHits.push({
      localStart: Math.max(0, m.start - lineStart),
      localEnd: Math.min(line.length, m.end - lineStart),
      active: i === activeMatchIdx,
    });
  }

  if (lineHits.length === 0) {
    return tokens.map((tok, idx) => renderTokenText(tok.text, tok.cls, idx, rainbowDepth));
  }

  const nodes: ReactNode[] = [];
  let cursor = 0;
  let keyIdx = 0;
  for (const tok of tokens) {
    const tokStart = cursor;
    const tokEnd = cursor + tok.text.length;
    let pos = tokStart;
    for (const hit of lineHits) {
      if (hit.localEnd <= pos) continue;
      if (hit.localStart >= tokEnd) break;
      if (hit.localStart > pos) {
        nodes.push(
          <span key={keyIdx++} className={tok.cls || undefined}>
            {tok.text.slice(pos - tokStart, hit.localStart - tokStart)}
          </span>,
        );
      }
      const segStart = Math.max(pos, hit.localStart);
      const segEnd = Math.min(tokEnd, hit.localEnd);
      nodes.push(
        <mark key={keyIdx++} className={`re-find-hit${hit.active ? " re-find-hit--active" : ""} ${tok.cls}`}>
          {tok.text.slice(segStart - tokStart, segEnd - tokStart)}
        </mark>,
      );
      pos = segEnd;
    }
    if (pos < tokEnd) {
      nodes.push(
        <span key={keyIdx++} className={tok.cls || undefined}>
          {tok.text.slice(pos - tokStart)}
        </span>,
      );
    }
    cursor = tokEnd;
  }
  return nodes;
}

interface Props {
  draft: string;
  lang: ConfigLang;
  highlightEnabled: boolean;
  readOnly: boolean;
  findOpen: boolean;
  findQuery: string;
  findCase: boolean;
  findIdx: number;
  contentRef: RefObject<HTMLTextAreaElement | null>;
  findInputRef: RefObject<HTMLInputElement | null>;
  onChangeDraft: (next: string) => void;
  onFindQueryChange: (next: string) => void;
  onFindCaseToggle: () => void;
  onFindIdxChange: (next: number) => void;
  onFindClose: () => void;
}

export function RemoteEditorSurface({
  draft,
  lang,
  highlightEnabled,
  readOnly,
  findOpen,
  findQuery,
  findCase,
  findIdx,
  contentRef,
  findInputRef,
  onChangeDraft,
  onFindQueryChange,
  onFindCaseToggle,
  onFindIdxChange,
  onFindClose,
}: Props) {
  const { t } = useI18n();
  const preRef = useRef<HTMLPreElement>(null);
  const gutterRef = useRef<HTMLDivElement>(null);
  const [rainbowEnabled, setRainbowEnabled] = useState(() => readTerminalPrefs().rainbowBracketsEnabled);
  useEffect(() => {
    const onPrefs = (e: Event) => {
      const next = (e as CustomEvent<TerminalPrefs>).detail ?? readTerminalPrefs();
      setRainbowEnabled(Boolean(next.rainbowBracketsEnabled));
    };
    const onRainbow = (e: Event) => {
      setRainbowEnabled(Boolean((e as CustomEvent<boolean>).detail));
    };
    window.addEventListener(TERMINAL_PREFS_EVENT, onPrefs);
    window.addEventListener(RAINBOW_BRACKETS_EVENT, onRainbow);
    return () => {
      window.removeEventListener(TERMINAL_PREFS_EVENT, onPrefs);
      window.removeEventListener(RAINBOW_BRACKETS_EVENT, onRainbow);
    };
  }, []);

  const displayDraft = useMemo(() => draft.replace(/\r\n/g, "\n"), [draft]);
  const lines = useMemo(() => displayDraft.split("\n"), [displayDraft]);
  const lineStartOffsets = useMemo(() => {
    const offsets: number[] = [];
    let acc = 0;
    for (let i = 0; i < lines.length; i++) {
      offsets.push(acc);
      acc += lines[i].length + 1;
    }
    return offsets;
  }, [lines]);

  const findMatches = useMemo(
    () => (findOpen ? findMatchesInText(displayDraft, findQuery, findCase) : []),
    [findOpen, displayDraft, findQuery, findCase],
  );
  const safeFindIdx =
    findMatches.length > 0 ? ((findIdx % findMatches.length) + findMatches.length) % findMatches.length : 0;

  function jumpToMatch(index: number) {
    if (findMatches.length === 0) return;
    const next = ((index % findMatches.length) + findMatches.length) % findMatches.length;
    onFindIdxChange(next);
    const hit = findMatches[next];
    const el = contentRef.current;
    if (el) {
      el.setSelectionRange(hit.start, hit.end);
      const targetTop = Math.max(0, hit.line * 20 - el.clientHeight / 3);
      el.scrollTop = targetTop;
      if (preRef.current) preRef.current.scrollTop = targetTop;
      if (gutterRef.current) gutterRef.current.scrollTop = targetTop;
    }
  }

  function handleScroll(el: HTMLTextAreaElement) {
    if (preRef.current) {
      preRef.current.scrollTop = el.scrollTop;
      preRef.current.scrollLeft = el.scrollLeft;
    }
    if (gutterRef.current) {
      gutterRef.current.scrollTop = el.scrollTop;
    }
  }

  const exceedsHighlightLimit = lines.length > REMOTE_EDITOR_HIGHLIGHT_LINE_LIMIT;
  const effectiveHighlight = highlightEnabled && !exceedsHighlightLimit;
  const tokenizedLines = useMemo(
    () => (effectiveHighlight ? lines.map((line) => tokenizeConfigLine(line, lang)) : null),
    [lines, lang, effectiveHighlight],
  );
  const showOverlay = !exceedsHighlightLimit && (highlightEnabled || (findOpen && findQuery.length > 0));

  const useRichEditor = supportsRichCodeEditor() && highlightEnabled && !exceedsHighlightLimit && !findOpen;

  return (
    <>
      {exceedsHighlightLimit && (
        <p role="status" className="border-b border-edge bg-panel/80 px-3 py-1 text-[11px] text-weak">
          {t("editor.largeFile", {
            limit: REMOTE_EDITOR_HIGHLIGHT_LINE_LIMIT.toLocaleString(),
            count: lines.length.toLocaleString(),
          })}
        </p>
      )}
      {findOpen && (
        <div className="re-findbar" role="search" aria-label={t("editor.findInFile")}>
          <input
            ref={findInputRef}
            aria-label={t("editor.findText")}
            placeholder={t("editor.findPlaceholder")}
            value={findQuery}
            onChange={(e) => onFindQueryChange(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                jumpToMatch(e.shiftKey ? safeFindIdx - 1 : safeFindIdx + 1);
              }
            }}
          />
          <span className="font-mono text-[11px] tabular-nums text-weak" aria-live="polite">
            {findQuery
              ? findMatches.length > 0
                ? `${safeFindIdx + 1} / ${findMatches.length}`
                : "0 / 0"
              : t("editor.enterQuery")}
          </span>
          <button
            type="button"
            className={`${button}${findCase ? " text-accent" : ""}`}
            aria-label={t("editor.matchCase")}
            aria-pressed={findCase}
            onClick={onFindCaseToggle}
          >
            Aa
          </button>
          <button
            type="button"
            className={button}
            aria-label={t("editor.previousMatch")}
            disabled={findMatches.length === 0}
            onClick={() => jumpToMatch(safeFindIdx - 1)}
          >
            <ChevronUp size={12} />
          </button>
          <button
            type="button"
            className={button}
            aria-label={t("editor.nextMatch")}
            disabled={findMatches.length === 0}
            onClick={() => jumpToMatch(safeFindIdx + 1)}
          >
            <ChevronDown size={12} />
          </button>
          <button type="button" className={button} aria-label={t("editor.closeFind")} onClick={onFindClose}>
            <X size={12} />
          </button>
        </div>
      )}

      {useRichEditor ? (
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
          <CodeEditor
            value={draft}
            onChange={onChangeDraft}
            language={lang}
            ariaLabel={t("editor.content")}
            readOnly={readOnly}
            className="h-full min-h-0 flex-1"
          />
        </div>
      ) : (
        <div className="re-editor-shell">
          <div ref={gutterRef} className="re-gutter" aria-hidden="true">
            {lines.map((_, idx) => (
              <div key={idx}>{idx + 1}</div>
            ))}
          </div>
          <div className="re-surface">
            {showOverlay &&
              (() => {
                const rainbowDepth = rainbowEnabled ? { value: 0 } : undefined;
                return (
                  <pre ref={preRef} aria-hidden="true" data-syntax-layer={lang} className="re-pre">
                    {lines.map((line, idx) => (
                      <Fragment key={idx}>
                        {renderLineWithHighlights(
                          line,
                          tokenizedLines ? tokenizedLines[idx] : null,
                          lineStartOffsets[idx] ?? 0,
                          findMatches,
                          safeFindIdx,
                          rainbowDepth,
                        )}
                        {idx < lines.length - 1 ? "\n" : "\u200b"}
                      </Fragment>
                    ))}
                  </pre>
                );
              })()}
            <textarea
              ref={contentRef}
              autoFocus
              aria-label={t("editor.content")}
              spellCheck={false}
              readOnly={readOnly}
              value={draft}
              onScroll={(e) => handleScroll(e.currentTarget)}
              onChange={(e) => onChangeDraft(e.target.value)}
              className={`re-textarea${showOverlay ? " re-textarea--overlay" : ""}`}
              wrap="off"
            />
          </div>
        </div>
      )}
    </>
  );
}
