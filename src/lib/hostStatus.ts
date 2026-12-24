import { tr } from "./i18n";

export interface HostSample {
  os: string;
  timestamp: number;
  load: number | null;
  load5?: number | null;
  load15?: number | null;
  cores?: number | null;
  uptime?: number | null;
  memoryTotal: number | null;
  memoryUsed: number | null;
  diskTotal: number | null;
  diskUsed: number | null;
  diskAvailable: number | null;
  cpuTotal: number | null;
  cpuIdle: number | null;
}

export function utilization(
  used: number | null | undefined,
  total: number | null | undefined,
): number | null {
  if (
    used == null ||
    total == null ||
    !Number.isFinite(used) ||
    !Number.isFinite(total) ||
    used < 0 ||
    total <= 0 ||
    used > total
  )
    return null;
  return (used / total) * 100;
}

// CPU counters are cumulative; the first sample cannot represent a utilization rate.
export function cpuUsage(previous: HostSample | null, next: HostSample): number | null {
  if (
    !previous ||
    previous.os !== next.os ||
    next.timestamp <= previous.timestamp ||
    previous.cpuTotal == null ||
    previous.cpuIdle == null ||
    next.cpuTotal == null ||
    next.cpuIdle == null
  )
    return null;
  const total = next.cpuTotal - previous.cpuTotal;
  const idle = next.cpuIdle - previous.cpuIdle;
  if (idle < 0 || idle > total) return null;
  return utilization(total - idle, total);
}

export function capacity(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value) || value < 0) return "—";
  return value >= 1024 ** 3
    ? `${(value / 1024 ** 3).toFixed(1)} GiB`
    : `${(value / 1024 ** 2).toFixed(0)} MiB`;
}

export function uptimeLabel(seconds: number | null | undefined, en = false): string {
  if (seconds == null || !Number.isFinite(seconds) || seconds < 0) return tr(en, "hosts.unavailable2");
  const days = Math.floor(seconds / 86400);
  const hours = Math.floor((seconds % 86400) / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  if (days) return tr(en, "hosts.uptimeDaysHours", { days, hours });
  if (hours) return tr(en, "hosts.uptimeHoursMinutes", { hours, minutes });
  return tr(en, "hosts.uptimeMinutes", { minutes });
}
