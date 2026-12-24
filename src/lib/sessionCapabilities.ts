/**
 * Canonical session & host file-transfer capability predicates.
 * Ensures Serial and Telnet sessions (which share `kind === "ssh"` in Tab)
 * are never treated as SFTP-capable file sessions.
 */
import type { Tab } from "../stores/session/types";
import type { Host } from "./types";

export function isSftpCapableTab(
  tab: Pick<Tab, "kind" | "protocol" | "sessionId"> | null | undefined,
): boolean {
  if (!tab || tab.kind !== "ssh" || !tab.sessionId) return false;
  const proto = (tab.protocol ?? "ssh").trim().toLowerCase();
  return proto === "" || proto === "ssh";
}

export function isSftpCapableOpenTab(
  tab: Pick<Tab, "kind" | "protocol" | "status" | "sessionId"> | null | undefined,
): boolean {
  return Boolean(tab && tab.status === "open" && isSftpCapableTab(tab));
}

export function isSftpCapableHost(host: Pick<Host, "protocol"> | null | undefined): boolean {
  if (!host) return false;
  const proto = (host.protocol ?? "ssh").trim().toLowerCase();
  return proto === "" || proto === "ssh";
}
