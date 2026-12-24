import { tr } from "../lib/i18n";
import { useMemo, useState } from "react";
import { Check, Search } from "lucide-react";
import type { Host } from "../lib/types";
import type { TargetScopeMode } from "../lib/schedulerScope";
import { useSessionStore } from "../stores/sessions";

interface Props {
  hosts: Host[];
  selectedIds: string[];
  onChange: (nextIds: string[]) => void;
  onDemandSsh: boolean;
  onDemandSshChange: (v: boolean) => void;
  targetScopeMode?: TargetScopeMode;
  en: boolean;
}

export function HostPicker({
  hosts,
  selectedIds,
  onChange,
  onDemandSsh,
  onDemandSshChange,
  targetScopeMode,
  en,
}: Props) {
  const tabs = useSessionStore((s) => s.tabs);
  const [query, setQuery] = useState("");
  const [groupFilter, setGroupFilter] = useState<string>("");

  const connectedHostIds = useMemo(
    () =>
      new Set(
        tabs.filter((t) => t.kind === "ssh" && t.status === "open" && t.hostId != null).map((t) => t.hostId!),
      ),
    [tabs],
  );

  const groups = useMemo(() => {
    const set = new Set<string>();
    for (const h of hosts) {
      if (h.group_name?.trim()) set.add(h.group_name.trim());
    }
    return Array.from(set).sort();
  }, [hosts]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return hosts
      .filter((h) => {
        if (groupFilter && (h.group_name?.trim() || "") !== groupFilter) return false;
        if (!q) return true;
        return `${h.alias} ${h.host} ${h.group_name ?? ""}`.toLowerCase().includes(q);
      })
      .sort((a, b) => {
        const aOn = connectedHostIds.has(a.id) ? 0 : 1;
        const bOn = connectedHostIds.has(b.id) ? 0 : 1;
        if (aOn !== bOn) return aOn - bOn;
        return a.alias.localeCompare(b.alias);
      });
  }, [hosts, query, groupFilter, connectedHostIds]);

  const toggle = (id: string) => {
    onChange(selectedIds.includes(id) ? selectedIds.filter((x) => x !== id) : [...selectedIds, id]);
  };

  const selectAllFiltered = () => {
    const merged = new Set(selectedIds);
    for (const h of filtered) merged.add(String(h.id));
    onChange(Array.from(merged));
  };

  return (
    <div className="space-y-2.5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <span className="text-[11px] font-medium text-neutral-200">{tr(en, "hosts.targetSshHosts")}</span>
          <span
            className={`rounded-full px-2 py-0.5 font-mono text-[10px] tabular-nums ${
              selectedIds.length > 0 ? "bg-white/[0.1] text-neutral-100" : "bg-white/[0.05] text-weak"
            }`}
          >
            {selectedIds.length > 0
              ? tr(en, "hosts.selected", { count: selectedIds.length })
              : targetScopeMode === "specific"
                ? tr(en, "scheduler.noHostsSelected")
                : targetScopeMode === "missing"
                  ? tr(en, "scheduler.scopeInvalidatedBadge")
                  : tr(en, "hosts.allConnectedSessions")}
          </span>
        </div>
        {hosts.length > 0 && (
          <div className="flex items-center gap-1.5 text-[11px]">
            <button
              type="button"
              onClick={selectAllFiltered}
              className="rounded px-1.5 py-0.5 text-weak transition-colors hover:bg-white/[0.06] hover:text-neutral-100"
            >
              {groupFilter || query ? tr(en, "hosts.selectFiltered") : tr(en, "hosts.all")}
            </button>
            {selectedIds.length > 0 && (
              <button
                type="button"
                onClick={() => onChange([])}
                className="rounded px-1.5 py-0.5 text-weak transition-colors hover:bg-white/[0.06] hover:text-neutral-100"
              >
                {tr(en, "common.clear")}
              </button>
            )}
          </div>
        )}
      </div>

      {hosts.length === 0 ? (
        <p className="rounded-xl border border-dashed border-white/[0.08] px-3 py-3 text-[11px] text-weak">
          {tr(en, "hosts.noSavedHostsYetActive")}
        </p>
      ) : (
        <div className="space-y-2 rounded-xl border border-white/[0.07] bg-white/[0.02] p-2.5">
          {/* Compact search + group pills when there are multiple hosts */}
          {(hosts.length >= 6 || groups.length > 0) && (
            <div className="flex flex-wrap items-center gap-2">
              <div className="relative min-w-[140px] flex-1">
                <Search
                  size={12}
                  className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-weak"
                />
                <input
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder={tr(en, "hosts.filterHosts")}
                  className="conch-input-glass w-full rounded-lg py-1 pr-2.5 pl-7 text-[11px] text-neutral-100 placeholder:text-weak/75"
                />
              </div>
              {groups.length > 0 && (
                <div className="flex flex-wrap gap-1">
                  <button
                    type="button"
                    onClick={() => setGroupFilter("")}
                    className={`rounded-md px-2 py-1 text-[10.5px] transition-colors ${
                      !groupFilter
                        ? "bg-white/[0.1] font-medium text-white"
                        : "text-weak hover:bg-white/[0.05] hover:text-neutral-200"
                    }`}
                  >
                    {tr(en, "common.all")}
                  </button>
                  {groups.slice(0, 5).map((g) => (
                    <button
                      key={g}
                      type="button"
                      onClick={() => setGroupFilter(groupFilter === g ? "" : g)}
                      className={`rounded-md px-2 py-1 text-[10.5px] transition-colors ${
                        groupFilter === g
                          ? "bg-white/[0.12] font-medium text-white"
                          : "text-weak hover:bg-white/[0.05] hover:text-neutral-200"
                      }`}
                    >
                      {g}
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}

          {/* Clean 2-column compact host grid */}
          <div className="grid max-h-[136px] grid-cols-1 gap-1.5 overflow-y-auto pr-0.5 sm:grid-cols-2">
            {filtered.map((h) => {
              const id = String(h.id);
              const checked = selectedIds.includes(id);
              const isOnline = connectedHostIds.has(h.id);
              return (
                <button
                  key={h.id}
                  type="button"
                  aria-pressed={checked}
                  onClick={() => toggle(id)}
                  className={`flex items-center justify-between gap-2 rounded-lg border px-2.5 py-1.5 text-left transition-all ${
                    checked
                      ? "border-white/[0.22] bg-white/[0.09] text-white"
                      : "border-white/[0.06] bg-white/[0.02] text-neutral-300 hover:border-white/[0.16] hover:bg-white/[0.05]"
                  }`}
                >
                  <div className="flex min-w-0 items-center gap-2">
                    <span
                      aria-hidden="true"
                      className={`flex h-4 w-4 shrink-0 items-center justify-center rounded border ${
                        checked
                          ? "border-neutral-200 bg-neutral-200 text-bg"
                          : "border-white/20 bg-black/30 text-transparent"
                      }`}
                    >
                      <Check size={10} strokeWidth={3} />
                    </span>
                    <div className="min-w-0">
                      <div className="flex items-center gap-1.5 truncate text-[11px] font-medium">
                        <span
                          className={`h-1.5 w-1.5 shrink-0 rounded-full ${isOnline ? "bg-ok" : "bg-neutral-600"}`}
                          title={isOnline ? tr(en, "hosts.connected") : tr(en, "hosts.offline")}
                        />
                        <span className="truncate">{h.alias}</span>
                      </div>
                      <div className="truncate font-mono text-[10px] text-weak">
                        {h.host}
                        {h.group_name ? ` · ${h.group_name}` : ""}
                      </div>
                    </div>
                  </div>
                </button>
              );
            })}
            {filtered.length === 0 && (
              <p className="col-span-full py-3 text-center text-[11px] text-weak">
                {tr(en, "hosts.noMatchingHosts")}
              </p>
            )}
          </div>
        </div>
      )}

      {/* On-demand SSH switch */}
      <div>
        <label
          className={`flex items-center justify-between gap-3 text-[11px] ${
            selectedIds.length === 0 ? "cursor-not-allowed text-weak" : "cursor-pointer text-neutral-300"
          }`}
        >
          <span className="leading-5">{tr(en, "hosts.autoOnDemandReadOnly")}</span>
          <input
            type="checkbox"
            className="conch-switch conch-switch-ok shrink-0"
            disabled={selectedIds.length === 0}
            checked={selectedIds.length > 0 && onDemandSsh}
            onChange={(e) => onDemandSshChange(e.target.checked)}
          />
        </label>
        {selectedIds.length === 0 && (
          <p className="mt-0.5 text-[10.5px] text-weak/80">{tr(en, "hosts.selectTargetHostsFirstTo")}</p>
        )}
      </div>
    </div>
  );
}
