/** Only remove IME-added spaces when the physical letters prove the intended commit. */
export function compositionTracker() {
  let active = false,
    initial = "",
    letters = "",
    exact = true;
  return {
    get active() {
      return active;
    },
    start() {
      active = true;
      letters = initial;
      initial = "";
      exact = true;
    },
    key(event: KeyboardEvent) {
      const letter = /^[a-z]$/i.test(event.key)
        ? event.key
        : event.key === "Unidentified" && /^Key[A-Z]$/.test(event.code)
          ? event.code.slice(3).toLowerCase()
          : "";
      const typed = !event.ctrlKey && !event.metaKey && !event.altKey ? letter : "";
      if (!active) {
        initial = event.keyCode === 229 ? typed : "";
        return;
      }
      if (event.key === "CapsLock" || event.key === "Shift" || (event.ctrlKey && event.code === "Space"))
        return;
      if (typed) letters += typed;
      else if (event.key === "Backspace") letters = letters.slice(0, -1);
      else if (!["Unidentified", "Control", "Meta", "Alt"].includes(event.key)) exact = false;
    },
    end(raw: string) {
      const text =
        exact && letters && /^[a-z ]+$/i.test(raw) && raw.includes(" ") && raw.replace(/ /g, "") === letters
          ? letters
          : raw;
      active = false;
      initial = "";
      return text;
    },
    keyup() {
      initial = "";
    },
    reset() {
      active = false;
      initial = "";
      letters = "";
      exact = false;
    },
  };
}

/** Capture before React's delegated onChange, preserving surrounding text and real spaces. */
export function registerFormIme(doc: Document, webkit: boolean) {
  if (!webkit) return () => {};
  type Field = HTMLInputElement | HTMLTextAreaElement;
  const states = new WeakMap<Field, ReturnType<typeof compositionTracker>>();
  let editing: { field: Field; before: string; start: number; end: number } | undefined;
  let pending: { field: Field; expected: string; value: string; caret: number } | undefined;
  const field = (event: Event): Field | null => {
    const el = event.target;
    return (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) &&
      !el.classList.contains("xterm-helper-textarea") &&
      el.selectionStart !== null
      ? el
      : null;
  };
  const tracker = (el: Field) => {
    let state = states.get(el);
    if (!state) {
      state = compositionTracker();
      states.set(el, state);
    }
    return state;
  };
  const normalize = (dispatch: boolean) => {
    const p = pending;
    if (!p || p.field.value !== p.expected) return;
    pending = undefined;
    const proto =
      p.field instanceof HTMLInputElement ? HTMLInputElement.prototype : HTMLTextAreaElement.prototype;
    Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(p.field, p.value);
    p.field.setSelectionRange(p.caret, p.caret);
    if (dispatch) p.field.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const keydown = (event: Event) => {
    const el = field(event);
    if (!el) return;
    const key = event as KeyboardEvent,
      state = tracker(el);
    if (key.key === "Enter" && (state.active || key.isComposing || key.keyCode === 229)) {
      // Keep application shortcuts out of candidate selection; allow the native IME commit.
      key.stopPropagation();
    }
    state.key(key);
  };
  const keyup = (event: Event) => {
    const el = field(event);
    if (el) tracker(el).keyup();
  };
  const start = (event: Event) => {
    const el = field(event);
    if (!el) return;
    pending = undefined;
    tracker(el).start();
    editing = { field: el, before: el.value, start: el.selectionStart!, end: el.selectionEnd! };
  };
  const end = (event: Event) => {
    const el = field(event);
    if (!el) return;
    const raw = (event as CompositionEvent).data,
      text = tracker(el).end(raw);
    if (editing?.field === el && raw !== text) {
      const { before, start, end } = editing;
      pending = {
        field: el,
        expected: before.slice(0, start) + raw + before.slice(end),
        value: before.slice(0, start) + text + before.slice(end),
        caret: start + text.length,
      };
      queueMicrotask(() => normalize(true));
    }
    editing = undefined;
  };
  const input = (event: Event) => {
    if (field(event) === pending?.field) normalize(false);
  };
  const reset = (event: Event) => {
    const el = field(event);
    if (!el) return;
    tracker(el).reset();
    if (editing?.field === el) editing = undefined;
    if (pending?.field === el) pending = undefined;
  };
  const listeners = {
    keydown,
    keyup,
    compositionstart: start,
    compositionend: end,
    input,
    paste: reset,
    blur: reset,
  };
  for (const [name, listener] of Object.entries(listeners)) doc.addEventListener(name, listener, true);
  return () => {
    pending = undefined;
    editing = undefined;
    for (const [name, listener] of Object.entries(listeners)) doc.removeEventListener(name, listener, true);
  };
}
