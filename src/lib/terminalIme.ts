import { compositionTracker } from "./composition";
/** Keep WebKit's preedit/key events separate from the committed terminal text. */
export function registerTerminalIme(
  input: HTMLTextAreaElement | undefined,
  webkit: boolean,
  onChange: (active: boolean) => void,
) {
  let composing = false;
  const tracker = compositionTracker();
  let commit: { raw: string; text: string } | undefined;
  const start = () => {
    composing = true;
    tracker.start();
    onChange(true);
  };
  const key = (event: KeyboardEvent) => tracker.key(event);
  const end = (event: CompositionEvent) => {
    const raw = event.data;
    commit = webkit && raw ? { raw, text: raw } : undefined;
    const text = tracker.end(raw);
    if (webkit && raw !== text) commit = { raw, text };
    composing = false;
    onChange(false);
  };
  const clearInitiatingLetter = () => tracker.keyup();
  const paste = () => {
    commit = undefined;
    tracker.reset();
  };
  const blur = () => {
    tracker.reset();
    // Some IMEs omit compositionend when focus leaves the textarea.
    // Do not keep swallowing regular keypresses after focus comes back.
    if (composing) {
      composing = false;
      onChange(false);
    }
  };
  // Capture runs before xterm's own composition handlers, without private xterm APIs.
  input?.addEventListener("compositionstart", start, true);
  input?.addEventListener("keydown", key, true);
  input?.addEventListener("compositionend", end, true);
  input?.addEventListener("keyup", clearInitiatingLetter, true);
  input?.addEventListener("blur", blur, true);
  input?.addEventListener("paste", paste, true);
  return {
    shouldIgnoreKey: (event: KeyboardEvent) =>
      webkit &&
      // Reject legacy keypresses during composition and non-text C1 key codes
      // (zsh can display these as <0088>, etc.). Keep clipboard data unchanged.
      ((event.type === "keypress" &&
        (composing || event.isComposing || (event.charCode >= 0x80 && event.charCode <= 0x9f))) ||
        (event.key.length === 1 && /^[\u0080-\u009f]$/.test(event.key)) ||
        (composing &&
          ((event.key === "Unidentified" && event.keyCode === 0) ||
            event.key === "Meta" ||
            (event.ctrlKey && event.code === "Space")))),
    filterData: (data: string) => {
      const pending = commit;
      commit = undefined;
      if (pending?.raw !== data) return data;
      // xterm retains committed text; a later IME can replace the entire textarea
      // and invalidate its composition offset. Clear only an already-sent commit.
      queueMicrotask(() => {
        if (!composing && input?.value.endsWith(pending.raw)) input.value = "";
      });
      return pending.text;
    },
    dispose: () => {
      commit = undefined;
      input?.removeEventListener("compositionstart", start, true);
      input?.removeEventListener("keydown", key, true);
      input?.removeEventListener("compositionend", end, true);
      input?.removeEventListener("keyup", clearInitiatingLetter, true);
      input?.removeEventListener("blur", blur, true);
      input?.removeEventListener("paste", paste, true);
    },
  };
}
