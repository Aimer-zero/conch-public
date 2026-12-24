import { useCallback, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import { createStore } from "zustand/vanilla";
import { useStore } from "zustand";
import {
  ArrowLeft,
  ArrowRight,
  Columns2,
  PanelBottom,
  Plug,
  ScrollText,
  TerminalSquare,
  X,
} from "lucide-react";
import { KubernetesRowActions } from "./KubernetesRowActions";
import type { KubeSavedTool } from "../../lib/kubeWorkspace";

type Tool = {
  id: string;
  origin: string;
  title: string;
  detail: string;
  terminal: boolean;
  target?: string;
  saved?: KubeSavedTool;
  close: () => void;
};
export function createToolWorkspace(pending: KubeSavedTool[] = []) {
  return createStore<{
    tools: Tool[];
    pending: KubeSavedTool[];
    active: Record<string, string>;
    ports: Record<string, HTMLElement | null>;
    dragged?: string;
  }>(() => ({ tools: [], pending, active: {}, ports: {} }));
}
export type ToolWorkspace = ReturnType<typeof createToolWorkspace>;
export const workspaceToolId = (group: string, id: string) => JSON.stringify([group, id]);

export function snapshotToolWorkspace(workspace: ToolWorkspace, groups: string[]): KubeSavedTool[] {
  const state = workspace.getState();
  return [
    ...state.pending,
    ...state.tools.flatMap((tool) => {
      if (!tool.saved) return [];
      const origin = groups.includes(tool.origin) ? tool.origin : (tool.target ?? "primary");
      if (!groups.includes(origin)) return [];
      return [
        {
          ...tool.saved,
          origin,
          id: origin === tool.origin ? tool.saved.id : tool.id,
          target: tool.target,
          mainActive: !!tool.target && state.active[tool.target] === tool.id,
        },
      ];
    }),
  ];
}

export function placeTool(workspace: ToolWorkspace, id: string, target?: string) {
  workspace.setState((state) => {
    const tool = state.tools.find((tool) => tool.id === id);
    if (!tool) return state;
    const tools = state.tools.map((tool) => (tool.id === id ? { ...tool, target } : tool));
    const active = { ...state.active };
    if (tool.target && active[tool.target] === id)
      active[tool.target] = tools.find((item) => item.target === tool.target)?.id ?? "";
    if (target) active[target] = id;
    return { tools, active, dragged: undefined };
  });
}

// A stable portal container preserves the terminal and log components when their display slot changes.
export function KubernetesToolSurface({
  workspace,
  id,
  origin,
  title,
  detail,
  terminal,
  saved,
  onClose,
  active,
  children,
}: {
  workspace: ToolWorkspace;
  id: string;
  origin: string;
  title: string;
  detail: string;
  terminal: boolean;
  saved?: KubeSavedTool;
  onClose: () => void;
  active: boolean;
  children: ReactNode;
}) {
  const home = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  const [element] = useState(() => {
    const node = document.createElement("div");
    node.className = "min-h-0 min-w-0 h-full flex-1";
    return node;
  });
  const state = useStore(workspace);
  const tool = state.tools.find((tool) => tool.id === id);
  useLayoutEffect(() => {
    workspace.setState((state) => {
      const restore = state.pending.find((item) => workspaceToolId(item.origin, item.id) === id);
      return {
        tools: [
          ...state.tools,
          {
            id,
            origin,
            title,
            detail,
            terminal,
            saved,
            target: restore?.target,
            close: () => close.current(),
          },
        ],
        pending: state.pending.filter((item) => item !== restore),
        ...(restore?.target && restore.mainActive
          ? { active: { ...state.active, [restore.target]: id } }
          : {}),
      };
    });
    return () => {
      element.remove();
      workspace.setState((state) => {
        const tools = state.tools.filter((tool) => tool.id !== id);
        const active = Object.fromEntries(
          Object.entries(state.active).map(([group, current]) => [
            group,
            current === id ? (tools.find((tool) => tool.target === group)?.id ?? "") : current,
          ]),
        );
        return { tools, active };
      });
    };
  }, [workspace, id, origin, element]);
  useLayoutEffect(() => {
    workspace.setState((state) =>
      state.tools.some(
        (tool) =>
          tool.id === id && (tool.title !== title || tool.detail !== detail || tool.terminal !== terminal),
      )
        ? { tools: state.tools.map((tool) => (tool.id === id ? { ...tool, title, detail, terminal } : tool)) }
        : state,
    );
  }, [workspace, id, title, detail, terminal]);
  const savedText = JSON.stringify(saved);
  useLayoutEffect(() => {
    workspace.setState((state) =>
      state.tools.some((tool) => tool.id === id && JSON.stringify(tool.saved) !== savedText)
        ? { tools: state.tools.map((tool) => (tool.id === id ? { ...tool, saved } : tool)) }
        : state,
    );
  }, [workspace, id, savedText]);
  useLayoutEffect(() => {
    const destination = tool?.target ? state.ports[tool.target] : home.current;
    if (destination && element.parentElement !== destination) destination.appendChild(element);
    element.hidden = tool?.target ? state.active[tool.target] !== id : !active;
  }, [state, element, tool, id, active]);
  return (
    <>
      <div
        ref={home}
        hidden={!!tool?.target || !active}
        className="min-h-0 min-w-0 flex-1 border-r border-edge last:border-r-0"
      />
      {createPortal(children, element)}
    </>
  );
}

export function KubernetesToolPort({ workspace, group }: { workspace: ToolWorkspace; group: string }) {
  const state = useStore(workspace);
  const bind = useCallback(
    (node: HTMLDivElement | null) => {
      workspace.setState((state) =>
        state.ports[group] === node ? state : { ports: { ...state.ports, [group]: node } },
      );
    },
    [workspace, group],
  );
  return (
    <div
      ref={bind}
      hidden={!state.active[group]}
      className="kube-main-tool min-h-0 min-w-0 flex-1 overflow-hidden"
      aria-label="主区域工具内容"
    />
  );
}

export function KubernetesToolTab({
  workspace,
  id,
  group,
  groups,
  disabled,
  onMove,
  main = false,
  onSelect,
  selected,
  buttonRef,
}: {
  workspace: ToolWorkspace;
  id: string;
  group: string;
  groups: string[];
  disabled: boolean;
  onMove: (id: string, target?: string) => void;
  main?: boolean;
  onSelect?: () => void;
  selected?: boolean;
  buttonRef?: RefObject<HTMLButtonElement | null>;
}) {
  const state = useStore(workspace);
  const tool = state.tools.find((tool) => tool.id === id);
  const button = useRef<HTMLButtonElement>(null);
  const active = main ? state.active[group] === id : selected;
  const focusPending = useRef(false);
  useLayoutEffect(() => {
    focusPending.current = !!(main && active);
  }, [main, active]);
  useLayoutEffect(() => {
    if (!focusPending.current || disabled || !button.current) return;
    focusPending.current = false;
    button.current.focus({ preventScroll: true });
  });
  if (!tool) return null;
  const at = groups.indexOf(group);
  const Icon = tool.title.startsWith("Attach") ? Plug : tool.terminal ? TerminalSquare : ScrollText;
  return (
    <div
      data-workspace-tool
      draggable={!disabled}
      className={`flex max-w-80 shrink-0 items-center border-r border-t border-edge ${active ? "border-t-accent bg-panel" : ""}`}
      onDragStart={(event) => {
        if (disabled) {
          event.preventDefault();
          return;
        }
        workspace.setState({ dragged: id });
        event.dataTransfer.setData("application/x-conch-tool", id);
        event.dataTransfer.effectAllowed = "move";
      }}
      onDragEnd={() => workspace.setState({ dragged: undefined })}
    >
      <button
        ref={(node) => {
          button.current = node;
          if (buttonRef) buttonRef.current = node;
        }}
        type="button"
        className="flex min-w-0 items-center gap-1.5 truncate px-2 py-1 text-xs"
        title={tool.detail}
        aria-label={main ? `工具标签 ${tool.title}` : undefined}
        aria-pressed={!!active}
        disabled={disabled}
        onClick={() => {
          if (main) workspace.setState((state) => ({ active: { ...state.active, [group]: id } }));
          else onSelect?.();
        }}
      >
        <Icon size={13} className={`shrink-0 ${active ? "text-accent" : "text-weak"}`} aria-hidden="true" />
        <span className="truncate">{tool.title}</span>
      </button>
      <KubernetesRowActions
        name={`工具 ${tool.title}`}
        contextHost="[data-workspace-tool]"
        disabled={disabled}
        actions={[
          ...(!main ? [{ label: "移到主区域", icon: PanelBottom, run: () => onMove(id, group) }] : []),
          {
            label: "移到左侧分组",
            icon: ArrowLeft,
            disabled: at <= 0,
            run: () => onMove(id, groups[at - 1]),
          },
          {
            label: groups[at + 1] ? "移到右侧分组" : "移到右侧新分组",
            icon: ArrowRight,
            run: () => onMove(id, groups[at + 1] ?? "new"),
          },
          ...(groups[at + 1]
            ? [{ label: "移到右侧新分组", icon: Columns2, run: () => onMove(id, "new") }]
            : []),
          ...(main ? [{ label: "移回原分组工具区", icon: PanelBottom, run: () => onMove(id) }] : []),
        ]}
      />
      {main && (
        <button
          className="toolbar-button shrink-0"
          aria-label={`关闭工具标签 ${tool.title}`}
          disabled={disabled}
          onClick={tool.close}
        >
          <X size={12} />
        </button>
      )}
    </div>
  );
}
