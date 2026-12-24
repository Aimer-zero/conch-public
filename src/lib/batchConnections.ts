import { useSessionStore } from "../stores/sessions";
import type { Host } from "./types";
export async function connectHost(host: Host, signal: AbortSignal): Promise<void> {
  const store = useSessionStore;
  if (signal.aborted) throw new Error("已停止连接");
  if (store.getState().tabs.some((t) => t.hostId === host.id && t.status === "open")) return;
  await store.getState().openSshTab(host);
  const tab = store
    .getState()
    .tabs.find((t) => t.hostId === host.id && ["open", "connecting", "reconnecting"].includes(t.status));
  if (!tab) throw new Error("连接失败，请检查认证或网络");
  await new Promise<void>((resolve, reject) => {
    let unlisten = () => {};
    const finish = (error?: Error) => {
      clearTimeout(timer);
      signal.removeEventListener("abort", abort);
      unlisten();
      error ? reject(error) : resolve();
    };
    const abort = () => {
      finish(new Error("已停止等待连接；未自动信任指纹"));
    };
    const timer = setTimeout(() => finish(new Error("等待连接/指纹确认超时，请处理连接标签后重试")), 120_000);
    const check = () => {
      const current = store.getState().tabs.find((t) => t.sessionId === tab.sessionId);
      if (current?.status === "open") finish();
      else if (!current || ["failed", "closed"].includes(current.status))
        finish(new Error("连接失败或指纹被拒绝"));
    };
    unlisten = store.subscribe(check);
    signal.addEventListener("abort", abort);
    if (signal.aborted) abort();
    else check();
  });
}
