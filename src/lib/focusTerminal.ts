import { useSessionStore } from "../stores/sessions";
export function focusTerminal() {
  requestAnimationFrame(() => {
    if (document.querySelector('[role="dialog"]')) return;
    const state = useSessionStore.getState();
    const tab = state.tabs.find((t) => t.id === state.activeId);
    const pane = Array.from(document.querySelectorAll<HTMLElement>("[data-pane]")).find(
      (el) => el.dataset.pane === tab?.id,
    );
    pane
      ?.querySelector<HTMLElement>(tab?.view === "agent" ? "[data-agent-composer]" : ".xterm-helper-textarea")
      ?.focus();
  });
}
