import type { StoreApi } from "zustand";
import type { JumpServerConnection } from "../../lib/jumpServer";
import type { SplitDirection, SplitNode } from "../../lib/splitTree";
import type { ShellDirectory } from "../../lib/terminalContext";
import type { Host, HostInput, LocalShellProfile } from "../../lib/types";
import type { SavedWorkspace } from "../../lib/workspace";
export interface Tab {
  id: string;
  title: string;
  workspaceId?: string;
  sessionId: string;
  kind: "local" | "ssh";
  hostId?: number;
  hostIdentity?: string;
  viaSid?: string;
  quick?: HostInput;
  status: "connecting" | "open" | "reconnecting" | "closed" | "failed";
  // 同一终端画布的输入模式：shell=命令，agent=内嵌对话（⌘I 切换）
  view: "shell" | "agent";
  resumeDirectory?: ShellDirectory | null;
  persistent?: string;
  transport?: "ssh" | "mosh";
  protocol?: "ssh" | "telnet" | "serial" | "jumpserver";
  encoding?: string;
  backspaceSequence?: "del" | "bs";
  disableMonitoring?: boolean;
  singlePty?: boolean;
  followShell?: boolean;
  shellPromptUser?: string;
  shellIdentityChanged?: boolean;
  filesOpen?: boolean;
  monitorOpen?: boolean;
  sftpPath?: string;
  agentSessionId?: number;
  agentTarget?: string;
  restoreIssue?: string;
  networkRecovery?: boolean;
  reconnectAttempt?: number;
  maxReconnectAttempts?: number;
  restoredPlaceholder?: boolean;
  localProfile?: LocalShellProfile;
}

export interface HostkeyPrompt {
  sid: string;
  hostId: number;
  fingerprint: string;
  changed: boolean;
  hostLabel: string;
  viaSid?: string;
  quick?: HostInput;
  reconnect?: boolean;
}

export type Placement =
  | boolean
  | { replaceId: string }
  | { splitDirection: SplitDirection; targetTabId?: string };
export interface WorkspaceLayout {
  activeId: string;
  direction: "columns" | "rows";
  focused: boolean;
  tree?: SplitNode;
}
export const workspaceId = (tab: Tab) => tab.workspaceId ?? tab.id;
export const keepsPersistentTabOnClose = (tab: Tab) =>
  !!tab.persistent && tab.status !== "failed" && tab.status !== "closed";
export function tabConnectedUsername(
  tab: Pick<Tab, "quick" | "hostIdentity">,
  host?: Pick<Host, "username">,
): string | undefined {
  if (tab.quick?.username) return tab.quick.username;
  if (tab.hostIdentity) {
    try {
      const parsed = JSON.parse(tab.hostIdentity);
      if (Array.isArray(parsed) && typeof parsed[2] === "string" && parsed[2].trim()) {
        return parsed[2];
      }
    } catch {
      /* ignore malformed hostIdentity */
    }
  }
  return host?.username;
}

export interface SessionState {
  tabs: Tab[];
  activeId: string | null;
  paneIds: string[];
  splitDirection: "columns" | "rows";
  layouts: Record<string, WorkspaceLayout>;
  restoreWorkspace: (hosts: Host[]) => Promise<void>;
  openWorkspace: (saved: SavedWorkspace) => void;
  updateTab: (
    id: string,
    patch: Partial<
      Pick<
        Tab,
        | "filesOpen"
        | "monitorOpen"
        | "sftpPath"
        | "agentSessionId"
        | "resumeDirectory"
        | "agentTarget"
        | "encoding"
        | "followShell"
        | "shellPromptUser"
        | "shellIdentityChanged"
      >
    >,
  ) => void;
  reconnectTabWithHost: (id: string, host: Host) => Promise<void>;
  cloneSshTab: (sourceTabId: string, placement?: Placement) => Promise<void>;
  startPersistent: (id: string) => Promise<void>;
  disconnectTab: (id: string) => Promise<void>;
  endPersistent: (id: string) => Promise<void>;
  closeWorkspace: (id: string) => Promise<void>;
  setSplitDirection: (direction: "columns" | "rows") => void;
  resizeSplit: (splitId: string, ratio: number) => void;
  unsplit: () => void;
  lastError: string | null;
  hostkeyPrompt: HostkeyPrompt | null;
  hostkeyQueue: HostkeyPrompt[];
  clearError: () => void;
  openLocalTab: (placement?: Placement, profile?: LocalShellProfile) => Promise<void>;
  openJumpServerTab: (connection: JumpServerConnection) => Promise<void>;
  openSshTab: (
    host: Host,
    viaSid?: string,
    quick?: HostInput,
    placement?: Placement,
    persistent?: string,
  ) => Promise<string | null | void>;
  closeTab: (id: string) => Promise<void>;
  reconnectTab: (id: string, force?: boolean) => Promise<void>;
  cancelReconnect: (id: string) => void;
  directoryResumed: (id: string) => void;
  setActive: (id: string) => void;
  setView: (id: string, view: "shell" | "agent") => void;
  resolveHostkey: (accept: boolean) => Promise<void>;
}

export type SessionSet = StoreApi<SessionState>["setState"];
export type SessionGet = StoreApi<SessionState>["getState"];
