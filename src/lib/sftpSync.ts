export interface SyncFileEntry {
  name: string;
  kind: string;
  size: number | null;
  modified?: number | null;
}

export type SyncStatus = "local_only" | "remote_only" | "changed" | "same";

export interface SyncDiffRow {
  name: string;
  status: SyncStatus;
  localSize: number | null;
  remoteSize: number | null;
  localModified: number | null;
  remoteModified: number | null;
}

/**
 * Compares direct file entries between a local folder and a remote SFTP directory.
 * Directories are excluded from direct single-file diff so incremental uploads remain predictable.
 */
export function computeDirSyncPlan(local: SyncFileEntry[], remote: SyncFileEntry[]): SyncDiffRow[] {
  const localMap = new Map<string, SyncFileEntry>();
  for (const e of local) {
    if (e.kind === "file") localMap.set(e.name, e);
  }
  const remoteMap = new Map<string, SyncFileEntry>();
  for (const e of remote) {
    if (e.kind === "file") remoteMap.set(e.name, e);
  }
  const names = new Set<string>([...localMap.keys(), ...remoteMap.keys()]);
  const rows: SyncDiffRow[] = [];
  for (const name of [...names].sort((a, b) => a.localeCompare(b))) {
    const l = localMap.get(name);
    const r = remoteMap.get(name);
    if (l && !r) {
      rows.push({
        name,
        status: "local_only",
        localSize: l.size,
        remoteSize: null,
        localModified: l.modified ?? null,
        remoteModified: null,
      });
    } else if (!l && r) {
      rows.push({
        name,
        status: "remote_only",
        localSize: null,
        remoteSize: r.size,
        localModified: null,
        remoteModified: r.modified ?? null,
      });
    } else if (l && r) {
      const sizeDiffers = l.size !== null && r.size !== null && l.size !== r.size;
      const timeDiffers = l.modified != null && r.modified != null && Math.abs(l.modified - r.modified) > 2;
      rows.push({
        name,
        status: sizeDiffers || timeDiffers ? "changed" : "same",
        localSize: l.size,
        remoteSize: r.size,
        localModified: l.modified ?? null,
        remoteModified: r.modified ?? null,
      });
    }
  }
  return rows;
}
