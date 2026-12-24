const NON_TEXT_INPUT_TYPES = new Set([
  "button",
  "checkbox",
  "color",
  "file",
  "hidden",
  "image",
  "radio",
  "range",
  "reset",
  "submit",
]);

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  if (target.tagName === "TEXTAREA") return true;
  if (target.tagName === "INPUT") {
    const type = ((target as HTMLInputElement).type || "text").toLowerCase();
    return !NON_TEXT_INPUT_TYPES.has(type);
  }
  return false;
}

function hasSelectionAtTarget(doc: Document, target: EventTarget | null): boolean {
  if (!(target instanceof Node)) return false;
  const sel = doc.defaultView?.getSelection?.();
  if (!sel || sel.isCollapsed || sel.rangeCount === 0 || !sel.toString().trim()) {
    return false;
  }
  const anchor = sel.getRangeAt(0).commonAncestorContainer;
  return anchor === target || anchor.contains(target) || target.contains(anchor);
}

/**
 * Suppresses the native WKWebView / browser right-click menu ("Reload", etc.)
 * on non-editable UI surfaces while preserving:
 * 1) custom context menus that already call `preventDefault()`,
 * 2) native Cut/Copy/Paste menus inside text inputs and textareas,
 * 3) native Copy menu when right-clicking directly on selected text.
 */
export function registerContextMenuGuard(doc: Document): () => void {
  const onContextMenu = (event: MouseEvent) => {
    if (event.defaultPrevented) return;
    if (isEditableTarget(event.target)) return;
    if (hasSelectionAtTarget(doc, event.target)) return;
    event.preventDefault();
  };
  doc.addEventListener("contextmenu", onContextMenu);
  return () => doc.removeEventListener("contextmenu", onContextMenu);
}
