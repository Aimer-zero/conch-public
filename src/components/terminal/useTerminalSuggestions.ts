import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import type { Terminal } from "@xterm/xterm";
import { completionQuery, completionValues } from "../../lib/dynamicCompletion";
import { ipc } from "../../lib/ipc";
import { placeShellSuggestions, shellSuggestionItems } from "../../lib/shellSuggestions";
import { readLastTerminalDirectory, readShellState } from "../../lib/terminalContext";
import type { Tab } from "../../stores/sessions";
import type { SuggestionEntry } from "./TerminalSuggestionsPopup";
import type { CursorAnchor } from "./terminalHelpers";

interface Options {
  sessionId: string;
  status: Tab["status"];
  active: boolean;
  agentMode: boolean;
  hintsEnabled: boolean;
  composing: boolean;
  command: string | null;
  selected: number;
  cursorAnchor: CursorAnchor;
  outerRef: RefObject<HTMLDivElement | null>;
  termRef: RefObject<Terminal | null>;
  historyRef: RefObject<string[]>;
  dismissedRef: RefObject<string | null>;
}

let sharedSnippets: string[] = [];
let sharedSnippetsLoaded = false;
let sharedSnippetsPending: Promise<void> | null = null;
const snippetSubscribers = new Set<(items: string[]) => void>();
let snippetListenersBound = false;

function refreshSharedSnippets(): void {
  if (sharedSnippetsPending) return;
  sharedSnippetsPending = ipc
    .settingsGet("terminal.snippets")
    .then((value) => {
      const items: unknown = JSON.parse(value ?? "[]");
      sharedSnippets = Array.isArray(items)
        ? items.flatMap((item) => (typeof item?.command === "string" ? [item.command] : []))
        : [];
      sharedSnippetsLoaded = true;
      for (const fn of snippetSubscribers) fn(sharedSnippets);
    })
    .catch(() => {
      sharedSnippets = [];
      sharedSnippetsLoaded = true;
      for (const fn of snippetSubscribers) fn(sharedSnippets);
    })
    .finally(() => {
      sharedSnippetsPending = null;
    });
}

function subscribeSharedSnippets(listener: (items: string[]) => void): () => void {
  snippetSubscribers.add(listener);
  if (!snippetListenersBound && typeof window !== "undefined") {
    snippetListenersBound = true;
    window.addEventListener("conch-snippets-changed", refreshSharedSnippets);
    window.addEventListener("focus", refreshSharedSnippets);
  }
  if (sharedSnippetsLoaded) listener(sharedSnippets);
  refreshSharedSnippets();
  return () => {
    snippetSubscribers.delete(listener);
    if (snippetSubscribers.size === 0 && snippetListenersBound && typeof window !== "undefined") {
      snippetListenersBound = false;
      window.removeEventListener("conch-snippets-changed", refreshSharedSnippets);
      window.removeEventListener("focus", refreshSharedSnippets);
    }
  };
}

export function useTerminalSuggestions({
  sessionId,
  status,
  active,
  agentMode,
  hintsEnabled,
  composing,
  command,
  selected,
  cursorAnchor,
  outerRef,
  termRef,
  historyRef,
  dismissedRef,
}: Options) {
  const [snippets, setSnippets] = useState<string[]>([]);
  const suggestionRef = useRef<HTMLDivElement>(null);
  const [suggestionPosition, setSuggestionPosition] =
    useState<ReturnType<typeof placeShellSuggestions>>(null);
  const completionCache = useRef(
    new Map<string, { at: number; result: ReturnType<typeof ipc.sessionComplete> }>(),
  );
  const [dynamic, setDynamic] = useState<{ command: string; values: string[] } | null>(null);

  useEffect(() => {
    setDynamic(null);
    if (status !== "open") completionCache.current.clear();
    const shell = readShellState(sessionId);
    if (
      !hintsEnabled ||
      !active ||
      status !== "open" ||
      agentMode ||
      composing ||
      shell?.identityChanged ||
      shell?.invocationHint ||
      shell?.state === "running"
    )
      return;
    const q = completionQuery(command, readLastTerminalDirectory(sessionId)?.path ?? null);
    if (!q) return;
    let stale = false;
    const timer = setTimeout(() => {
      const key = JSON.stringify([sessionId, q.kind, q.directory]);
      let cached = completionCache.current.get(key);
      if (!cached || Date.now() - cached.at > 5000) {
        if (completionCache.current.size >= 16)
          completionCache.current.delete(completionCache.current.keys().next().value!);
        cached = { at: Date.now(), result: ipc.sessionComplete(sessionId, q.kind, q.directory) };
        completionCache.current.set(key, cached);
      }
      void cached.result
        .then((values) => {
          if (!stale) setDynamic({ command: command!, values: completionValues(q, values) });
        })
        .catch(() => {});
    }, 250);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  }, [command, sessionId, status, active, agentMode, composing, hintsEnabled]);

  useEffect(() => {
    return subscribeSharedSnippets(setSnippets);
  }, []);

  const suggestionEntries: SuggestionEntry[] =
    hintsEnabled &&
    active &&
    status === "open" &&
    !agentMode &&
    !composing &&
    command !== dismissedRef.current
      ? (() => {
          const seen = new Set<string>();
          const merged: SuggestionEntry[] = [];
          for (const v of dynamic?.command === command ? dynamic.values : []) {
            if (!seen.has(v)) {
              seen.add(v);
              merged.push({ value: v, source: "dynamic" });
            }
          }
          for (const item of shellSuggestionItems(command, historyRef.current, snippets, 6)) {
            if (!seen.has(item.value)) {
              seen.add(item.value);
              merged.push(item);
            }
          }
          return merged.slice(0, 6);
        })()
      : [];

  const suggestions = suggestionEntries.map((item) => item.value);
  const suggestionsRef = useRef({ command, suggestions, selected });
  suggestionsRef.current = { command, suggestions, selected };
  const suggestionsId = `shell-suggestions-${sessionId}`;

  useLayoutEffect(() => {
    const popup = suggestionRef.current;
    const outer = outerRef.current;
    if (!popup || !outer) return;
    setSuggestionPosition(
      placeShellSuggestions(
        cursorAnchor,
        { width: popup.getBoundingClientRect().width, height: popup.scrollHeight },
        outer.getBoundingClientRect(),
      ),
    );
  }, [cursorAnchor, suggestions.length, outerRef]);

  useEffect(() => {
    const popup = suggestionRef.current;
    const option = popup?.querySelector<HTMLElement>('[aria-selected="true"]');
    if (!popup || !option) return;
    if (option.offsetTop < popup.scrollTop) popup.scrollTop = option.offsetTop;
    else if (option.offsetTop + option.offsetHeight > popup.scrollTop + popup.clientHeight)
      popup.scrollTop = option.offsetTop + option.offsetHeight - popup.clientHeight;
  }, [selected]);

  useEffect(() => {
    const input = termRef.current?.textarea;
    if (!input) return;
    if (suggestions.length) {
      input.setAttribute("aria-autocomplete", "list");
      input.setAttribute("aria-controls", suggestionsId);
      input.setAttribute("aria-activedescendant", `${suggestionsId}-${selected}`);
    } else {
      input.removeAttribute("aria-autocomplete");
      input.removeAttribute("aria-controls");
      input.removeAttribute("aria-activedescendant");
    }
  }, [suggestions.length, suggestionsId, selected, termRef]);

  const clearCompletionCache = useCallback(() => {
    completionCache.current.clear();
  }, []);

  return {
    suggestionsId,
    suggestionRef,
    suggestionEntries,
    suggestions,
    suggestionsRef,
    suggestionPosition,
    clearCompletionCache,
  };
}
