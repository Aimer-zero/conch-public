import type { Terminal } from "@xterm/xterm";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  applyBackspaceSequence,
  isPasswordPromptLine,
  resolveBroadcastPeers,
  useBroadcastStore,
} from "../../lib/broadcastInput";
import { useI18nStore } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import { assessPaste } from "../../lib/pasteGuard";
import { readLastTerminalDirectory } from "../../lib/terminalContext";
import { extractUrlsFromLine } from "../../lib/terminalPrefs";
import { useSessionStore, workspaceId, type Tab } from "../../stores/sessions";
import { useToastStore } from "../../stores/toast";
import type { PendingPasteState } from "./TerminalOverlays";

export interface CursorAnchor {
  top: number;
  left: number;
  lineHeight: number;
}

let lastBroadcastPauseToastAt = 0;

export function broadcastTerminalData(currentTab: Tab | undefined, data: string, currentLine = "") {
  if (!currentTab) return;
  const ws = workspaceId(currentTab);
  const bState = useBroadcastStore.getState();
  const allTabs = useSessionStore.getState().tabs;
  const peers = resolveBroadcastPeers(
    allTabs,
    currentTab,
    !!bState.byWorkspace[ws],
    !!bState.allowProduction[ws],
    bState.groupByTab,
  );
  if (!peers.length) return;
  if (isPasswordPromptLine(currentLine)) {
    const now = Date.now();
    if (now - lastBroadcastPauseToastAt > 4000) {
      lastBroadcastPauseToastAt = now;
      const msg = useI18nStore.getState().t("shellParity.broadcastPasswordPaused");
      useToastStore.getState().push("info", msg);
    }
    return;
  }
  for (const peerSid of peers) {
    const peerTab = allTabs.find((t) => t.sessionId === peerSid);
    const mapped = applyBackspaceSequence(data, peerTab?.backspaceSequence);
    void ipc.ptyWrite(peerSid, mapped).catch(() => {});
  }
}

export function formatSerialHexLine(bytes: Uint8Array, withTimestamp: boolean): string {
  const hex = Array.from(bytes, (b) => b.toString(16).toUpperCase().padStart(2, "0")).join(" ");
  const ascii = Array.from(bytes, (b) => (b >= 0x20 && b <= 0x7e ? String.fromCharCode(b) : ".")).join("");
  const prefix = withTimestamp ? `[${new Date().toTimeString().slice(0, 8)}] ` : "";
  return `${prefix}${hex}  |${ascii}|\r\n`;
}

export function extractClipboardLocalFilePaths(dt: DataTransfer | null): string[] {
  if (!dt) return [];
  const paths: string[] = [];
  const uriList = dt.getData("text/uri-list") || "";
  for (const rawLine of uriList.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith("#")) continue;
    if (line.startsWith("file://")) {
      try {
        const url = new URL(line);
        const decoded = decodeURIComponent(url.pathname);
        if (decoded) paths.push(decoded);
      } catch {
        // ignore invalid file URI
      }
    }
  }
  if (paths.length === 0 && dt.files && dt.files.length > 0) {
    for (const file of Array.from(dt.files)) {
      const nativePath = (file as File & { path?: string }).path;
      if (nativePath) paths.push(nativePath);
    }
  }
  return Array.from(new Set(paths));
}

export function uploadPastedFilesToSession(
  sessionId: string,
  agentTab: Tab | undefined,
  filePaths: string[],
) {
  const rawDir = readLastTerminalDirectory(sessionId)?.path || agentTab?.sftpPath;
  const targetDir = rawDir?.trim() && rawDir.trim() !== "~" ? rawDir.trim() : ".";
  const displayDir = rawDir?.trim() || "~";
  const t = useI18nStore.getState().t;
  useToastStore.getState().push("info", t("shellParity.filePasteUploading", { dir: displayDir }));
  void ipc
    .sftpTransfer(sessionId, targetDir, null, "upload", () => {}, false, filePaths, null, "skip")
    .then((summary) => {
      useToastStore.getState().push("success", summary ? `${summary} → ${displayDir}` : displayDir);
    })
    .catch((err) => {
      useToastStore.getState().push("error", String(err));
    });
}

export function pasteClipboardWithGuard(
  term: Terminal | null,
  onNeedConfirm: (pending: PendingPasteState) => void,
) {
  void navigator.clipboard
    ?.readText()
    .then((text) => {
      if (!text || !term) return;
      const assessment = assessPaste(text);
      if (assessment.needsConfirm) onNeedConfirm({ text, assessment });
      else term.paste(text);
    })
    .catch(() => {});
}

export function attachTerminalUrlLinkProvider(term: Terminal) {
  if (typeof term.registerLinkProvider !== "function") return undefined;
  return term.registerLinkProvider({
    provideLinks(bufferLineNumber, callback) {
      const line = term.buffer?.active?.getLine(bufferLineNumber - 1)?.translateToString(true);
      if (!line) {
        callback(undefined);
        return;
      }
      const urls = extractUrlsFromLine(line);
      if (!urls.length) {
        callback(undefined);
        return;
      }
      callback(
        urls.map(({ url, start, end }) => ({
          range: {
            start: { x: start + 1, y: bufferLineNumber },
            end: { x: end, y: bufferLineNumber },
          },
          text: url,
          activate(_event, text) {
            void openUrl(text).catch(() => window.open(text, "_blank", "noopener,noreferrer"));
          },
        })),
      );
    },
  });
}
