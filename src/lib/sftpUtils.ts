import type { RemoteEntry } from "./types";

export type SftpSortKey = "name" | "size" | "modified";
export type SftpSortDir = "asc" | "desc";

export const SFTP_BOOKMARKS = [
  { label: "主目录", path: "." },
  { label: "/var/log", path: "/var/log" },
  { label: "/etc/nginx", path: "/etc/nginx" },
  { label: "/tmp", path: "/tmp" },
  { label: "/", path: "/" },
] as const;

export function sortAndFilterEntries(
  entries: RemoteEntry[],
  query: string,
  sortKey: SftpSortKey,
  sortDir: SftpSortDir,
): RemoteEntry[] {
  const q = query.trim().toLowerCase();
  const filtered = q ? entries.filter((e) => e.name.toLowerCase().includes(q)) : [...entries];
  const factor = sortDir === "asc" ? 1 : -1;

  filtered.sort((a, b) => {
    const aDir = a.kind === "directory" ? 0 : 1;
    const bDir = b.kind === "directory" ? 0 : 1;
    if (aDir !== bDir) return aDir - bDir;
    if (sortKey === "size") {
      return ((a.size ?? -1) - (b.size ?? -1)) * factor;
    }
    if (sortKey === "modified") {
      return ((a.modified ?? -1) - (b.modified ?? -1)) * factor;
    }
    return a.name.localeCompare(b.name) * factor;
  });

  return filtered;
}

export function shellQuotePosix(path: string): string {
  return `'${path.replace(/'/g, `'\\''`)}'`;
}
