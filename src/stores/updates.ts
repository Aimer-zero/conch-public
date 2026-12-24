import { create } from "zustand";
import { ipc } from "../lib/ipc";

export interface UpdateInfo {
  configured: boolean;
  installSupported: boolean;
  installReason: string | null;
  currentVersion: string;
  version: string | null;
  notes: string | null;
  phase: string;
  downloaded: number;
  total: number | null;
  blockers: { kind: string; sid: string | null; label: string }[];
  error: string | null;
  autoCheck: boolean;
  lastChecked: number | null;
  source: string | null;
  result: string | null;
}
export const useUpdateStore = create<{ info: UpdateInfo | null; receive: (info: UpdateInfo) => void }>(
  (set) => ({
    info: null,
    receive: (info) => set({ info }),
  }),
);
export async function refreshUpdateStatus() {
  const info = await ipc.updateStatus();
  if (info) useUpdateStore.getState().receive(info);
  return info;
}
