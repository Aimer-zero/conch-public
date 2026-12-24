import {
  Fragment,
  Suspense,
  lazy,
  memo,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type RefObject,
} from "react";
import type { KubeScope } from "../../lib/kube";
import { useI18n } from "../../lib/i18n";
import { parityV2Ipc } from "../../lib/parityV2Ipc";
import { tokenizeConfigLine } from "../../lib/syntaxHighlight";
import {
  extractYamlDocHeader,
  isPotentialCrdHeader,
  registerDynamicCrdSchema,
} from "../editor/kubeYamlIntel";
import "../sftp/RemoteEditor.css";
import { renderLineWithHighlights, type FindMatch } from "../sftp/RemoteEditorSurface";

const LazyCodeEditor = lazy(() => import("../editor/CodeEditor").then((m) => ({ default: m.CodeEditor })));

function supportsRichCodeEditor(): boolean {
  if (typeof window === "undefined" || typeof document === "undefined") return false;
  return typeof Range !== "undefined" && typeof Range.prototype.getClientRects === "function";
}

const HIGHLIGHT_LINE_LIMIT = 3000;
const loadedSchemaCountCache = new Map<string, number>();

export interface KubeYamlCodeEditorProps {
  value: string;
  activeMatch?: FindMatch;
  onChange: (value: string) => void;
  ariaLabel: string;
  kubeScope?: KubeScope;
  readOnly?: boolean;
  disabled?: boolean;
  placeholder?: string;
  heightClass?: string;
  textareaRef?: RefObject<HTMLTextAreaElement | null>;
  onKeyDown?: (event: KeyboardEvent<HTMLTextAreaElement>) => void;
}

export const KubeYamlCodeEditor = memo(function KubeYamlCodeEditor({
  value,
  onChange,
  ariaLabel,
  kubeScope,
  activeMatch,
  readOnly = false,
  disabled = false,
  placeholder,
  heightClass = "h-[49vh]",
  textareaRef,
  onKeyDown,
}: KubeYamlCodeEditorProps) {
  const { t } = useI18n();
  const [crdSchemaBadge, setCrdSchemaBadge] = useState<{ kind: string; count: number } | null>(null);
  const header = useMemo(() => extractYamlDocHeader(value), [value]);

  useEffect(() => {
    if (!kubeScope || !isPotentialCrdHeader(header.apiVersion, header.kind)) {
      setCrdSchemaBadge(null);
      return;
    }
    const cacheKey = `${kubeScope.context}|${header.apiVersion}|${header.kind}`;
    const existing = loadedSchemaCountCache.get(cacheKey);
    if (existing !== undefined) {
      setCrdSchemaBadge(existing > 0 ? { kind: header.kind!, count: existing } : null);
      return;
    }
    let active = true;
    const timer = window.setTimeout(() => {
      void parityV2Ipc
        .kubeCrdSchema(kubeScope, { apiVersion: header.apiVersion, kind: header.kind })
        .then((res) => {
          if (!active) return;
          loadedSchemaCountCache.set(cacheKey, res.fieldCount);
          if (res.fieldCount > 0) {
            registerDynamicCrdSchema(res);
            setCrdSchemaBadge({ kind: res.kind || header.kind!, count: res.fieldCount });
          } else {
            setCrdSchemaBadge(null);
          }
        })
        .catch(() => {
          if (active) setCrdSchemaBadge(null);
        });
    }, 350);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [kubeScope, header.apiVersion, header.kind]);
  const internalRef = useRef<HTMLTextAreaElement>(null);
  const editorRef = textareaRef ?? internalRef;
  const preRef = useRef<HTMLPreElement>(null);
  const gutterRef = useRef<HTMLDivElement>(null);

  const normalized = useMemo(() => value.replace(/\r\n/g, "\n"), [value]);
  const lines = useMemo(() => normalized.split("\n"), [normalized]);
  const highlightActive = lines.length <= HIGHLIGHT_LINE_LIMIT && normalized.length <= 128 * 1024;
  const lineNumbers = useMemo(
    () => Array.from({ length: lines.length }, (_, i) => i + 1).join("\n"),
    [lines.length],
  );
  const tokenizedLines = useMemo(
    () => (highlightActive ? lines.map((line) => tokenizeConfigLine(line, "yaml")) : null),
    [lines, highlightActive],
  );

  const coloredLines = useMemo(
    () =>
      tokenizedLines?.map((tokens) =>
        tokens.map((token, i) => (
          <span key={i} className={token.cls || undefined}>
            {token.text}
          </span>
        )),
      ),
    [tokenizedLines],
  );
  const hitLineStart = activeMatch ? normalized.lastIndexOf("\n", activeMatch.start - 1) + 1 : 0;
  const showOverlay = highlightActive || !!activeMatch;

  function syncScroll(el: HTMLTextAreaElement) {
    if (preRef.current) {
      preRef.current.scrollTop = el.scrollTop;
      preRef.current.scrollLeft = el.scrollLeft;
    }
    if (gutterRef.current) {
      gutterRef.current.scrollTop = el.scrollTop;
    }
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    onKeyDown?.(event);
    if (event.defaultPrevented || readOnly || disabled) return;
    if (event.key === "Tab") {
      event.preventDefault();
      const el = event.currentTarget;
      const start = el.selectionStart ?? 0;
      const end = el.selectionEnd ?? start;
      if (event.shiftKey) {
        // Outdent current line by up to 2 leading spaces
        const lineStart = value.lastIndexOf("\n", Math.max(0, start - 1)) + 1;
        const prefix = value.slice(lineStart, lineStart + 2);
        const removeCount = prefix.startsWith("  ")
          ? 2
          : prefix.startsWith(" ") || prefix.startsWith("\t")
            ? 1
            : 0;
        if (removeCount > 0) {
          const next = value.slice(0, lineStart) + value.slice(lineStart + removeCount);
          onChange(next);
          requestAnimationFrame(() => {
            el.setSelectionRange(
              Math.max(lineStart, start - removeCount),
              Math.max(lineStart, end - removeCount),
            );
          });
        }
      } else {
        const next = value.slice(0, start) + "  " + value.slice(end);
        onChange(next);
        requestAnimationFrame(() => {
          el.setSelectionRange(start + 2, start + 2);
        });
      }
    }
  }

  const richEditor = supportsRichCodeEditor();
  if (richEditor) {
    return (
      <div
        className={`flex min-w-0 w-full flex-col overflow-hidden rounded border border-edge ${heightClass} ${disabled ? "opacity-60" : ""}`}
      >
        {crdSchemaBadge && (
          <div className="flex items-center justify-between border-b border-edge bg-sidebar px-2.5 py-1 font-mono text-[10.5px] text-ok">
            <span>
              {crdSchemaBadge.kind} · {t("kube.crdSchema.loaded", { count: crdSchemaBadge.count })}
            </span>
          </div>
        )}
        <Suspense fallback={<div className="h-full w-full flex-1 bg-bg" />}>
          <LazyCodeEditor
            value={value}
            onChange={onChange}
            language="yaml"
            kubeIntel
            ariaLabel={ariaLabel}
            readOnly={readOnly}
            disabled={disabled}
            placeholder={placeholder}
            className="h-full w-full flex-1"
          />
        </Suspense>
      </div>
    );
  }

  return (
    <div
      className={`re-editor-shell min-w-0 w-full rounded border border-edge ${heightClass} ${disabled ? "opacity-60" : ""}`}
    >
      <div ref={gutterRef} className="re-gutter whitespace-pre" aria-hidden="true">
        {lineNumbers}
      </div>
      <div className="re-surface">
        {showOverlay && (
          <pre ref={preRef} aria-hidden="true" data-syntax-layer="yaml" className="re-pre">
            {value.length === 0 && placeholder ? (
              <span className="text-weak/60">{placeholder}</span>
            ) : !highlightActive && activeMatch ? (
              <>
                {normalized.slice(0, activeMatch.start)}
                <mark className="re-find-hit re-find-hit--active">
                  {normalized.slice(activeMatch.start, activeMatch.end)}
                </mark>
                {normalized.slice(activeMatch.end)}
              </>
            ) : (
              lines.map((line, idx) => (
                <Fragment key={idx}>
                  {activeMatch?.line === idx
                    ? renderLineWithHighlights(
                        line,
                        tokenizedLines?.[idx] ?? null,
                        hitLineStart,
                        [activeMatch],
                        0,
                      )
                    : coloredLines?.[idx]}
                  {idx < lines.length - 1 ? "\n" : "\u200b"}
                </Fragment>
              ))
            )}
          </pre>
        )}
        <textarea
          ref={editorRef}
          aria-label={ariaLabel}
          value={value}
          placeholder={highlightActive ? undefined : placeholder}
          disabled={disabled}
          readOnly={readOnly}
          spellCheck={false}
          wrap="off"
          onKeyDown={handleKeyDown}
          onScroll={(event) => syncScroll(event.currentTarget)}
          onChange={(event) => onChange(event.target.value)}
          className={`re-textarea${showOverlay ? " re-textarea--overlay" : ""}`}
        />
      </div>
    </div>
  );
});
