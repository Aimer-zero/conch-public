/**
 * Pure Ink-Black CodeMirror 6 theme & highlight style aligned with Conch's
 * carbon-ink chrome (#0e0e10 / #131316 / #1b1b1f / #2a2a30) and muted semantic palette.
 */
import { HighlightStyle, syntaxHighlighting } from "@codemirror/language";
import type { Extension } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { tags as t } from "@lezer/highlight";

const conchEditorTheme = EditorView.theme(
  {
    "&": {
      color: "#e4e4e9",
      backgroundColor: "#111114",
      fontSize: "12.5px",
      fontFamily:
        '"JetBrains Mono", "SF Mono", ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace',
      height: "100%",
    },
    "&.cm-focused": {
      outline: "none",
    },
    ".cm-scroller": {
      overflow: "auto",
      lineHeight: "1.6",
      fontFamily: "inherit",
    },
    ".cm-content": {
      caretColor: "#fafafa",
      padding: "8px 0",
    },
    ".cm-cursor, .cm-dropCursor": {
      borderLeftColor: "#fafafa",
      borderLeftWidth: "1.5px",
    },
    ".cm-selectionBackground, &.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, ::selection":
      {
        backgroundColor: "rgba(255, 255, 255, 0.14)",
      },
    ".cm-activeLine": {
      backgroundColor: "rgba(255, 255, 255, 0.03)",
    },
    ".cm-gutters": {
      backgroundColor: "#111114",
      color: "#63636e",
      borderRight: "1px solid rgba(255, 255, 255, 0.07)",
      userSelect: "none",
      paddingRight: "4px",
    },
    ".cm-activeLineGutter": {
      backgroundColor: "rgba(255, 255, 255, 0.04)",
      color: "#d1d1d8",
    },
    ".cm-foldGutter .cm-gutterElement": {
      padding: "0 4px",
      cursor: "pointer",
      color: "#63636e",
    },
    ".cm-foldGutter .cm-gutterElement:hover": {
      color: "#e4e4e9",
    },
    ".cm-foldPlaceholder": {
      backgroundColor: "rgba(255, 255, 255, 0.08)",
      border: "1px solid rgba(255, 255, 255, 0.14)",
      color: "#a1a1aa",
      borderRadius: "4px",
      padding: "0 5px",
      margin: "0 3px",
      fontSize: "11px",
    },
    ".cm-matchingBracket, .cm-nonmatchingBracket": {
      backgroundColor: "rgba(255, 255, 255, 0.12)",
      outline: "1px solid rgba(255, 255, 255, 0.28)",
      borderRadius: "2px",
    },
    ".cm-searchMatch": {
      backgroundColor: "rgba(217, 155, 82, 0.22)",
      outline: "1px solid rgba(217, 155, 82, 0.45)",
      borderRadius: "2px",
    },
    ".cm-searchMatch.cm-searchMatch-selected": {
      backgroundColor: "rgba(217, 155, 82, 0.45)",
    },
    ".cm-panels": {
      backgroundColor: "#17171b",
      color: "#e4e4e9",
      borderBottom: "1px solid #2a2a30",
    },
    ".cm-panels.cm-panels-top": {
      borderBottom: "1px solid #2a2a30",
    },
    ".cm-panels.cm-panels-bottom": {
      borderTop: "1px solid #2a2a30",
    },
    ".cm-panel.cm-search": {
      padding: "6px 10px",
      fontSize: "11.5px",
      display: "flex",
      flexWrap: "wrap",
      alignItems: "center",
      gap: "6px",
    },
    ".cm-panel.cm-search input, .cm-panel.cm-search button": {
      fontSize: "11.5px",
      borderRadius: "5px",
      border: "1px solid rgba(255, 255, 255, 0.12)",
      backgroundColor: "#202026",
      color: "#f3f3f6",
      padding: "2px 7px",
    },
    ".cm-panel.cm-search button:hover": {
      backgroundColor: "#2a2a32",
    },
    ".cm-tooltip": {
      backgroundColor: "#18181d",
      border: "1px solid rgba(255, 255, 255, 0.14)",
      borderRadius: "8px",
      boxShadow: "0 12px 32px rgba(0, 0, 0, 0.65)",
      color: "#e4e4e9",
      overflow: "hidden",
    },
    ".cm-tooltip-autocomplete": {
      "& > ul": {
        fontFamily:
          '"JetBrains Mono", "SF Mono", ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace',
        fontSize: "11.5px",
        maxHeight: "220px",
      },
      "& > ul > li": {
        padding: "3px 8px",
      },
      "& > ul > li[aria-selected]": {
        backgroundColor: "rgba(255, 255, 255, 0.11)",
        color: "#ffffff",
      },
    },
    ".cm-completionLabel": {
      color: "#f3f3f6",
    },
    ".cm-completionDetail": {
      color: "#8e8e98",
      marginLeft: "8px",
      fontStyle: "normal",
    },
    ".cm-completionInfo": {
      padding: "8px 10px",
      fontSize: "11.5px",
      lineHeight: "1.45",
      color: "#d1d1d8",
      borderLeft: "1px solid rgba(255, 255, 255, 0.08)",
      maxWidth: "300px",
    },
    ".cm-conch-hover": {
      padding: "8px 11px",
      maxWidth: "340px",
      fontSize: "11.5px",
      lineHeight: "1.5",
    },
    ".cm-conch-hover-title": {
      fontFamily: "inherit",
      fontWeight: "600",
      color: "#ffffff",
      marginBottom: "3px",
      display: "flex",
      alignItems: "center",
      gap: "6px",
    },
    ".cm-conch-hover-type": {
      fontSize: "10px",
      padding: "1px 5px",
      borderRadius: "4px",
      backgroundColor: "rgba(255, 255, 255, 0.08)",
      color: "#a1a1aa",
    },
    ".cm-conch-hover-desc": {
      color: "#b4b4be",
    },
    ".cm-lintRange-error": {
      backgroundImage: "none",
      textDecoration: "underline wavy #e56b6f",
      textUnderlineOffset: "3px",
    },
    ".cm-lintRange-warning": {
      backgroundImage: "none",
      textDecoration: "underline wavy #d99b52",
      textUnderlineOffset: "3px",
    },
    ".cm-diagnostic": {
      padding: "5px 9px",
      fontSize: "11.5px",
    },
    ".cm-diagnostic-error": {
      borderLeft: "3px solid #e56b6f",
    },
    ".cm-diagnostic-warning": {
      borderLeft: "3px solid #d99b52",
    },
    ".cm-placeholder": {
      color: "#63636e",
    },
  },
  { dark: true },
);

const conchHighlightStyle = HighlightStyle.define([
  { tag: [t.keyword, t.modifier, t.operatorKeyword], color: "#93c5fd" },
  { tag: [t.controlKeyword, t.definitionKeyword], color: "#a5b4fc" },
  { tag: [t.propertyName, t.attributeName, t.labelName], color: "#e4e4e9" },
  { tag: [t.string, t.special(t.string), t.inserted], color: "#4cc38a" },
  { tag: [t.number, t.integer, t.float, t.bool, t.atom], color: "#d99b52" },
  { tag: [t.comment, t.lineComment, t.blockComment], color: "#686874", fontStyle: "italic" },
  { tag: [t.typeName, t.className, t.namespace], color: "#cbd5e1" },
  { tag: [t.function(t.variableName), t.function(t.propertyName)], color: "#f3f3f6" },
  { tag: [t.variableName, t.definition(t.variableName)], color: "#d4d4dc" },
  { tag: [t.operator, t.punctuation, t.separator], color: "#8e8e98" },
  { tag: [t.tagName], color: "#93c5fd" },
  { tag: [t.heading], color: "#ffffff", fontWeight: "600" },
  { tag: [t.invalid, t.deleted], color: "#e56b6f" },
]);

export const conchCodeMirrorTheme: Extension = [conchEditorTheme, syntaxHighlighting(conchHighlightStyle)];
