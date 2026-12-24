import { invoke } from "@tauri-apps/api/core";

export interface TransferQueueConfig {
  maxGlobal: number;
  maxPerHost: number;
  rateLimitKbps: number;
}

export const DEFAULT_TRANSFER_QUEUE_CONFIG: TransferQueueConfig = {
  maxGlobal: 2,
  maxPerHost: 2,
  rateLimitKbps: 0,
};

export function transferQueueConfigGet(): Promise<TransferQueueConfig> {
  return invoke<TransferQueueConfig>("transfer_queue_config_get");
}

export function transferQueueConfigSet(config: TransferQueueConfig): Promise<TransferQueueConfig> {
  return invoke<TransferQueueConfig>("transfer_queue_config_set", { config });
}

export function transferQueueClearFinished(): Promise<number> {
  return invoke<number>("transfer_queue_clear_finished");
}

export function formatTransferEta(
  transferred: number,
  total: number,
  speedBytesPerSec: number,
): string | null {
  if (!Number.isFinite(speedBytesPerSec) || speedBytesPerSec <= 0) return null;
  if (!Number.isFinite(total) || total <= 0) return null;
  const remaining = Math.max(0, total - Math.max(0, transferred));
  if (remaining === 0) return "即将完成";
  const secs = Math.max(1, Math.ceil(remaining / speedBytesPerSec));
  if (secs < 60) return `剩余 ${secs}s`;
  if (secs < 3600) {
    const mins = Math.floor(secs / 60);
    const remSecs = secs % 60;
    return remSecs > 0 ? `剩余 ${mins}m ${remSecs}s` : `剩余 ${mins}m`;
  }
  const hours = Math.floor(secs / 3600);
  const mins = Math.floor((secs % 3600) / 60);
  return mins > 0 ? `剩余 ${hours}h ${mins}m` : `剩余 ${hours}h`;
}

export function formatRateLimitKbps(kbps: number): string {
  if (!Number.isFinite(kbps) || kbps <= 0) return "不限速";
  if (kbps >= 1024 && kbps % 1024 === 0) return `${kbps / 1024} MB/s`;
  if (kbps >= 1024) return `${(kbps / 1024).toFixed(1)} MB/s`;
  return `${Math.round(kbps)} KB/s`;
}
