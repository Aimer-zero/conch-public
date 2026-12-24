/**
 * Reusable Pure Ink-Black CodeMirror 6 editor component for Conch:
 * - Zero web workers, full ESM, instant render in Tauri WKWebView
 * - Code folding, bracket matching, auto-close brackets, multi-cursor, built-in Find/Replace (Mod+F)
 * - Kubernetes OpenAPI/CRD YAML autocomplete + hover docs + real-time linter
 * - SQL schema-aware autocomplete + Redis CLI completion + Mod+Enter execute hook
 */
import {
  autocompletion,
  closeBrackets,
  closeBracketsKeymap,
  completionKeymap,
} from "@codemirror/autocomplete";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { bracketMatching, foldGutter, foldKeymap, indentOnInput } from "@codemirror/language";
import { linter, lintGutter } from "@codemirror/lint";
import { highlightSelectionMatches, search, searchKeymap } from "@codemirror/search";
import { Compartment, EditorState, type Extension } from "@codemirror/state";
import {
  drawSelection,
  dropCursor,
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  keymap,
  lineNumbers,
  placeholder as cmPlaceholder,
} from "@codemirror/view";
import { memo, useEffect, useRef } from "react";
import { conchCodeMirrorTheme } from "./conchTheme";
import { resolveEditorLanguage, type CodeEditorLanguage } from "./languageRegistry";
import type { SqlDialectKind } from "./sqlIntel";

/** 编辑器需要浏览器提供文本选区的布局信息。 */
export function supportsRichCodeEditor(): boolean {
  if (typeof window === "undefined" || typeof document === "undefined") return false;
  return typeof Range !== "undefined" && typeof Range.prototype.getClientRects === "function";
}

export interface CodeEditorProps {
  value: string;
  onChange: (next: string) => void;
  language?: CodeEditorLanguage | string;
  ariaLabel?: string;
  readOnly?: boolean;
  disabled?: boolean;
  placeholder?: string;
  className?: string;
  kubeIntel?: boolean;
  sqlDialect?: SqlDialectKind;
  sqlSchema?: Record<string, string[]>;
  defaultTable?: string;
  lineWrapping?: boolean;
  showFoldGutter?: boolean;
  onSubmitModEnter?: () => void;
  onSaveModS?: () => void;
}

export const CodeEditor = memo(function CodeEditor({
  value,
  onChange,
  language = "plain",
  ariaLabel,
  readOnly = false,
  disabled = false,
  placeholder,
  className = "",
  kubeIntel = false,
  sqlDialect = "postgres",
  sqlSchema,
  defaultTable,
  lineWrapping = false,
  showFoldGutter = true,
  onSubmitModEnter,
  onSaveModS,
}: CodeEditorProps) {
  const hostRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const onChangeRef = useRef(onChange);
  const onSubmitRef = useRef(onSubmitModEnter);
  const onSaveRef = useRef(onSaveModS);
  onChangeRef.current = onChange;
  onSubmitRef.current = onSubmitModEnter;
  onSaveRef.current = onSaveModS;

  const langCompartment = useRef(new Compartment());
  const readOnlyCompartment = useRef(new Compartment());
  const intelCompartment = useRef(new Compartment());
  const wrapCompartment = useRef(new Compartment());
  const placeholderCompartment = useRef(new Compartment());

  const loadIntelExtensions = async (wantKube: boolean, lang: string): Promise<Extension[]> => {
    if (wantKube) {
      const { kubeYamlCompletionSource, kubeYamlHoverTooltip, lintKubeYamlText } = await import(
        "./kubeYamlIntel"
      );
      return [
        autocompletion({ override: [kubeYamlCompletionSource], activateOnTyping: true }),
        kubeYamlHoverTooltip(),
        lintGutter(),
        linter((v) => lintKubeYamlText(v.state.doc), { delay: 300 }),
      ];
    }
    if (lang === "redis") {
      const { redisCompletionSource } = await import("./sqlIntel");
      return [autocompletion({ override: [redisCompletionSource], activateOnTyping: true })];
    }
    return [autocompletion({ activateOnTyping: true })];
  };

  useEffect(() => {
    const container = hostRef.current;
    if (!container) return;

    const customKeys = keymap.of([
      {
        key: "Mod-Enter",
        run: () => {
          if (!onSubmitRef.current) return false;
          onSubmitRef.current();
          return true;
        },
      },
      {
        key: "Mod-s",
        run: () => {
          if (!onSaveRef.current) return false;
          onSaveRef.current();
          return true;
        },
      },
      indentWithTab,
    ]);

    const state = EditorState.create({
      doc: value,
      extensions: [
        lineNumbers(),
        highlightActiveLineGutter(),
        ...(showFoldGutter ? [foldGutter()] : []),
        history(),
        drawSelection(),
        dropCursor(),
        EditorState.allowMultipleSelections.of(true),
        indentOnInput(),
        bracketMatching(),
        closeBrackets(),
        highlightActiveLine(),
        highlightSelectionMatches(),
        search({ top: true }),
        conchCodeMirrorTheme,
        customKeys,
        keymap.of([
          ...closeBracketsKeymap,
          ...defaultKeymap,
          ...searchKeymap,
          ...historyKeymap,
          ...foldKeymap,
          ...completionKeymap,
        ]),
        EditorView.contentAttributes.of({
          ...(ariaLabel ? { "aria-label": ariaLabel } : {}),
          spellcheck: "false",
          autocorrect: "off",
          autocapitalize: "off",
        }),
        langCompartment.current.of([]),
        readOnlyCompartment.current.of([
          EditorState.readOnly.of(readOnly || disabled),
          EditorView.editable.of(!readOnly && !disabled),
        ]),
        intelCompartment.current.of([autocompletion({ activateOnTyping: true })]),
        wrapCompartment.current.of(lineWrapping ? EditorView.lineWrapping : []),
        placeholderCompartment.current.of(placeholder ? cmPlaceholder(placeholder) : []),
        EditorView.updateListener.of((update) => {
          if (update.docChanged) {
            const nextText = update.state.doc.toString();
            onChangeRef.current(nextText);
          }
        }),
      ],
    });

    const view = new EditorView({ state, parent: container });
    viewRef.current = view;
    return () => {
      view.destroy();
      viewRef.current = null;
    };
    // Mount once; dynamic props flow through Compartments below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Sync external `value` without jumping cursor/scroll
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    const current = view.state.doc.toString();
    if (value !== current) {
      view.dispatch({
        changes: { from: 0, to: current.length, insert: value },
      });
    }
  }, [value]);

  useEffect(() => {
    let cancelled = false;
    void resolveEditorLanguage(language, { sqlDialect, sqlSchema, defaultTable }).then((ext) => {
      if (cancelled || !viewRef.current) return;
      viewRef.current.dispatch({
        effects: langCompartment.current.reconfigure(ext),
      });
    });
    return () => {
      cancelled = true;
    };
  }, [language, sqlDialect, sqlSchema, defaultTable]);

  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({
      effects: readOnlyCompartment.current.reconfigure([
        EditorState.readOnly.of(readOnly || disabled),
        EditorView.editable.of(!readOnly && !disabled),
      ]),
    });
  }, [readOnly, disabled]);

  useEffect(() => {
    let cancelled = false;
    void loadIntelExtensions(kubeIntel, language).then((ext) => {
      if (cancelled || !viewRef.current) return;
      viewRef.current.dispatch({
        effects: intelCompartment.current.reconfigure(ext),
      });
    });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [kubeIntel, language]);

  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({
      effects: wrapCompartment.current.reconfigure(lineWrapping ? EditorView.lineWrapping : []),
    });
  }, [lineWrapping]);

  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({
      effects: placeholderCompartment.current.reconfigure(placeholder ? cmPlaceholder(placeholder) : []),
    });
  }, [placeholder]);

  return (
    <div
      ref={hostRef}
      data-testid="conch-code-editor"
      data-editor-engine="codemirror6"
      data-editor-lang={language}
      className={`min-h-0 min-w-0 overflow-hidden ${disabled ? "opacity-60" : ""} ${className}`}
    />
  );
});
