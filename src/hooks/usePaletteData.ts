import { useEffect, useState } from "react";
import { ipc } from "../lib/ipc";
import { opsEngineIpc, type ServiceTopology } from "../lib/opsEngineIpc";
import { validSnippet, type Snippet } from "../lib/terminalTools";
import type { Host, RecentTask } from "../lib/types";
import { parseNamedWorkspaces, type NamedWorkspace } from "../lib/workspace";
import { useToastStore } from "../stores/toast";

export function usePaletteData(paletteOpen: boolean, workspaceRevision: number, hosts: Host[]) {
  const [namedWorkspaces, setNamedWorkspaces] = useState<NamedWorkspace[]>([]);
  const [snippets, setSnippets] = useState<Snippet[]>([]);
  const [recentTasks, setRecentTasks] = useState<RecentTask[]>([]);
  const [services, setServices] = useState<ServiceTopology[]>([]);

  useEffect(() => {
    if (!paletteOpen) return;
    let alive = true;
    void Promise.allSettled([
      ipc.settingsGet("workspaces.v1"),
      ipc.settingsGet("terminal.snippets"),
      ipc.agentRecentTasks(),
      opsEngineIpc.topologyList(true),
    ]).then((results) => {
      if (!alive) return;
      const [workspaces, commands, tasks, topo] = results;
      try {
        if (workspaces.status === "rejected") throw workspaces.reason;
        setNamedWorkspaces(parseNamedWorkspaces(workspaces.value, hosts));
      } catch (e) {
        setNamedWorkspaces([]);
        useToastStore.getState().push("error", String(e));
      }
      try {
        if (commands.status === "rejected") throw commands.reason;
        const values = JSON.parse(commands.value ?? "[]");
        if (
          !Array.isArray(values) ||
          !values.every(
            (v) =>
              v &&
              typeof v.name === "string" &&
              typeof v.command === "string" &&
              typeof v.id === "string" &&
              validSnippet(v),
          )
        ) {
          throw Error("命令库格式损坏，原数据已保留。");
        }
        setSnippets(values);
      } catch (e) {
        setSnippets([]);
        useToastStore.getState().push("error", String(e));
      }
      if (tasks.status === "fulfilled") setRecentTasks(tasks.value ?? []);
      else {
        setRecentTasks([]);
        useToastStore.getState().push("error", String(tasks.reason));
      }
      if (topo.status === "fulfilled" && Array.isArray(topo.value?.services)) {
        setServices(topo.value.services);
      } else {
        setServices([]);
      }
    });
    return () => {
      alive = false;
    };
  }, [paletteOpen, workspaceRevision, hosts]);

  return { namedWorkspaces, snippets, recentTasks, services };
}
