import type { HostSample } from "./hostStatus";
export interface MonitorSample extends HostSample {
  rx: number | null;
  tx: number | null;
}
export function percent(used: number | null, total: number | null): number | null {
  return used !== null && total !== null && total > 0 && used >= 0 && used <= total
    ? (100 * used) / total
    : null;
}
export function rates(now: MonitorSample, prev?: MonitorSample) {
  const seconds = prev ? (now.timestamp - prev.timestamp) / 1000 : 0;
  const rate = (key: "rx" | "tx") =>
    prev && seconds > 0 && now[key] !== null && prev[key] !== null && now[key]! >= prev[key]!
      ? (now[key]! - prev[key]!) / seconds
      : null;
  const total = now.cpuTotal !== null && prev?.cpuTotal != null ? now.cpuTotal - prev.cpuTotal : null;
  const idle = now.cpuIdle !== null && prev?.cpuIdle != null ? now.cpuIdle - prev.cpuIdle : null;
  return {
    rx: rate("rx"),
    tx: rate("tx"),
    cpu: total !== null && idle !== null && idle >= 0 ? percent(total - idle, total) : null,
  };
}
export function bytes(n: number | null): string {
  if (n === null) return "不可用";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let i = 0;
  while (n >= 1024 && i < 4) {
    n /= 1024;
    i++;
  }
  return `${n.toFixed(i ? 1 : 0)} ${units[i]}`;
}
