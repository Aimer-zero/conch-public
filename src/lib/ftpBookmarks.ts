import { ipc } from "./ipc";

export const FTP_BOOKMARKS_SETTING_KEY = "ftp.bookmarks.v1";
const MAX_BOOKMARKS = 30;

export interface FtpConnectionConfig {
  host: string;
  port: number;
  username: string;
  tls: boolean;
}

export interface FtpSiteBookmark extends FtpConnectionConfig {
  id: string;
  name: string;
  updatedAt: number;
}

/**
 * Matches the OS keychain key format used by FtpDialog so passwords saved
 * via `ftp.last` remain compatible with multi-site bookmarks.
 */
export function ftpSecretKey(config: FtpConnectionConfig): string {
  return `ftp.${JSON.stringify({
    host: config.host,
    port: config.port,
    username: config.username,
    tls: config.tls,
  })}.password`;
}

export function defaultBookmarkName(config: FtpConnectionConfig): string {
  const host = config.host.trim();
  const user = config.username.trim();
  const portSuffix = config.port && config.port !== 21 ? `:${config.port}` : "";
  return user ? `${user}@${host}${portSuffix}` : `${host}${portSuffix}`;
}

function sanitizeBookmark(raw: unknown): FtpSiteBookmark | null {
  if (!raw || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  const host = typeof r.host === "string" ? r.host.trim() : "";
  const username = typeof r.username === "string" ? r.username : "";
  const port =
    typeof r.port === "number" && Number.isInteger(r.port) && r.port >= 1 && r.port <= 65535 ? r.port : 21;
  const tls = typeof r.tls === "boolean" ? r.tls : true;
  if (!host) return null;
  const id =
    typeof r.id === "string" && r.id.trim()
      ? r.id.trim()
      : `${tls ? "ftps" : "ftp"}:${username}@${host}:${port}`;
  const name =
    typeof r.name === "string" && r.name.trim()
      ? r.name.trim()
      : defaultBookmarkName({ host, port, username, tls });
  const updatedAt = typeof r.updatedAt === "number" && Number.isFinite(r.updatedAt) ? r.updatedAt : 0;
  // Intentionally construct a clean object so passwords can never leak into settings JSON.
  return { id, name, host, port, username, tls, updatedAt };
}

export function parseFtpBookmarks(raw: string | null | undefined): FtpSiteBookmark[] {
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const seen = new Set<string>();
    const items: FtpSiteBookmark[] = [];
    for (const item of parsed) {
      const clean = sanitizeBookmark(item);
      if (!clean || seen.has(clean.id)) continue;
      seen.add(clean.id);
      items.push(clean);
    }
    items.sort((a, b) => b.updatedAt - a.updatedAt);
    return items.slice(0, MAX_BOOKMARKS);
  } catch {
    return [];
  }
}

export async function loadFtpBookmarks(): Promise<FtpSiteBookmark[]> {
  if (typeof ipc.settingsGet !== "function") return [];
  try {
    const raw = await ipc.settingsGet(FTP_BOOKMARKS_SETTING_KEY);
    return parseFtpBookmarks(raw);
  } catch {
    return [];
  }
}

export async function saveFtpBookmarks(bookmarks: FtpSiteBookmark[]): Promise<FtpSiteBookmark[]> {
  const clean = bookmarks
    .map(sanitizeBookmark)
    .filter((b): b is FtpSiteBookmark => b !== null)
    .slice(0, MAX_BOOKMARKS);
  if (typeof ipc.settingsSet === "function") {
    await ipc.settingsSet(FTP_BOOKMARKS_SETTING_KEY, JSON.stringify(clean));
  }
  return clean;
}

export function upsertFtpBookmark(
  existing: FtpSiteBookmark[],
  input: { id?: string | null; name?: string; config: FtpConnectionConfig },
): { list: FtpSiteBookmark[]; saved: FtpSiteBookmark } {
  const host = input.config.host.trim();
  const port =
    Number.isInteger(input.config.port) && input.config.port >= 1 && input.config.port <= 65535
      ? input.config.port
      : 21;
  const username = input.config.username;
  const tls = Boolean(input.config.tls);
  const match = existing.find(
    (b) =>
      (input.id && b.id === input.id) ||
      (b.host === host && b.port === port && b.username === username && b.tls === tls),
  );
  const id =
    match?.id ??
    (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function"
      ? crypto.randomUUID()
      : `ftp-${Date.now()}`);
  const name = input.name?.trim() || match?.name || defaultBookmarkName({ host, port, username, tls });
  const saved: FtpSiteBookmark = {
    id,
    name,
    host,
    port,
    username,
    tls,
    updatedAt: Date.now(),
  };
  const rest = existing.filter((b) => b.id !== id);
  return {
    list: [saved, ...rest].slice(0, MAX_BOOKMARKS),
    saved,
  };
}

export function removeFtpBookmark(existing: FtpSiteBookmark[], id: string): FtpSiteBookmark[] {
  return existing.filter((b) => b.id !== id);
}
