import { ipc } from "./ipc";
import { useToastStore } from "../stores/toast";
import { useSessionStore } from "../stores/sessions";

/**
 * Automatically starts saved `autoStart` SSH tunnels (both local `-L` and dynamic SOCKS5 `-D`)
 * bound to `hostId` whenever an SSH session connects or reconnects.
 * Failures are swallowed gracefully so they never interrupt terminal startup.
 */
export async function startAutoTunnelsForHost(sid: string, hostId?: number): Promise<number> {
  if (!hostId || hostId <= 0) return 0;
  try {
    const configs = await ipc.sshTunnelConfigList(hostId);
    const autoConfigs = (Array.isArray(configs) ? configs : []).filter((c) => c.autoStart);
    if (!autoConfigs.length) return 0;

    const active = await ipc.sshTunnelList().catch(() => []);
    const activeList = Array.isArray(active) ? active : [];
    const openSids = new Set(
      useSessionStore
        .getState()
        .tabs.filter((t) => t.kind === "ssh" && t.status === "open")
        .map((t) => t.sessionId),
    );
    let started = 0;

    for (const cfg of autoConfigs) {
      // Skip if the same session already has this tunnel running
      const alreadyRunningOnSameSid = activeList.some(
        (t) =>
          t.sid === sid &&
          t.mode === cfg.mode &&
          ((cfg.localPort > 0 && t.localPort === cfg.localPort) ||
            (cfg.mode === "local" && t.remoteHost === cfg.remoteHost && t.remotePort === cfg.remotePort)),
      );
      if (alreadyRunningOnSameSid) continue;

      // Stop stale tunnel on the same fixed localPort ONLY if its owner session is no longer open
      if (cfg.localPort > 0) {
        const conflicting = activeList.find((t) => t.localPort === cfg.localPort && t.sid !== sid);
        if (conflicting) {
          if (openSids.has(conflicting.sid)) {
            continue;
          }
          await ipc.sshTunnelStop(conflicting.id).catch(() => {});
        }
      }

      try {
        if (cfg.mode === "socks5") {
          await ipc.sshTunnelStartSocks5(sid, cfg.label, cfg.localPort);
        } else if (cfg.mode === "remote") {
          await ipc.sshTunnelStartRemote(
            sid,
            cfg.label,
            cfg.remotePort,
            cfg.remoteHost || "127.0.0.1",
            cfg.localPort,
          );
        } else {
          await ipc.sshTunnelStart(sid, cfg.label, cfg.localPort, cfg.remoteHost, cfg.remotePort);
        }
        started += 1;
      } catch {
        // Ignore individual port conflict errors during background auto-start
      }
    }

    if (started > 0) {
      useToastStore.getState().push("success", `已自动拉起 ${started} 条 SSH 隧道`);
    }
    return started;
  } catch {
    return 0;
  }
}
