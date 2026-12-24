import { useCallback, useEffect, useMemo, useState } from "react";
import { Copy, Fingerprint, RefreshCw, Search, Trash2 } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { ultimateParityIpc, type KnownHostEntry } from "../../lib/ultimateParityIpc";
import { useToastStore } from "../../stores/toast";

export function KnownHostsManagerSection() {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);
  const [entries, setEntries] = useState<KnownHostEntry[]>([]);
  const [query, setQuery] = useState("");
  const [loading, setLoading] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const list = await ultimateParityIpc.knownHostList();
      setEntries(Array.isArray(list) ? list : []);
    } catch (e) {
      pushToast("error", String(e));
    } finally {
      setLoading(false);
    }
  }, [pushToast]);

  useEffect(() => {
    void load();
  }, [load]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return entries;
    return entries.filter(
      (e) =>
        e.host.toLowerCase().includes(q) ||
        String(e.port).includes(q) ||
        e.fingerprint.toLowerCase().includes(q) ||
        e.keyType.toLowerCase().includes(q),
    );
  }, [entries, query]);

  async function removeOne(entry: KnownHostEntry) {
    try {
      await ultimateParityIpc.knownHostDelete(entry.host, entry.port);
      setEntries((prev) => prev.filter((e) => !(e.host === entry.host && e.port === entry.port)));
      pushToast("success", t("knownHosts.deleted", { host: entry.host, port: entry.port }));
    } catch (e) {
      pushToast("error", String(e));
    }
  }

  async function clearAll() {
    try {
      const count = await ultimateParityIpc.knownHostClear();
      setEntries([]);
      pushToast("success", t("knownHosts.cleared", { count }));
    } catch (e) {
      pushToast("error", String(e));
    }
  }

  return (
    <div className="space-y-3 rounded-xl border border-edge bg-panel p-4 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h4 className="flex items-center gap-1.5 text-sm font-semibold text-neutral-100">
          <Fingerprint size={14} className="text-neutral-300" />
          {t("knownHosts.title")}
          <span className="rounded border border-edge bg-raised px-1.5 py-0.5 font-mono text-[10px] text-weak">
            {entries.length}
          </span>
        </h4>
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={() => void load()}
            className="rounded-md border border-edge bg-bg px-2 py-1 text-[11px] text-weak hover:bg-raised hover:text-neutral-100"
          >
            <RefreshCw size={11} className={loading ? "animate-spin" : ""} />
          </button>
          {entries.length > 0 && (
            <button
              type="button"
              onClick={() => void clearAll()}
              className="rounded-md border border-danger/35 bg-danger/10 px-2.5 py-1 text-[11px] text-danger hover:bg-danger/20"
            >
              {t("knownHosts.clearAll")}
            </button>
          )}
        </div>
      </div>

      {entries.length > 0 && (
        <div className="relative">
          <Search
            size={12}
            className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-weak"
          />
          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t("knownHosts.search")}
            className="w-full rounded-md border border-edge bg-bg py-1.5 pl-7 pr-2.5 text-xs text-neutral-100"
          />
        </div>
      )}

      {filtered.length === 0 ? (
        <p className="py-2 text-[11px] text-weak">{t("knownHosts.empty")}</p>
      ) : (
        <ul className="divide-y divide-edge overflow-hidden rounded-lg border border-edge bg-bg/60">
          {filtered.map((entry) => (
            <li
              key={`${entry.host}:${entry.port}`}
              className="flex flex-wrap items-center justify-between gap-2 px-3 py-2"
            >
              <div className="min-w-0 flex-1 space-y-0.5">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="font-mono font-medium text-neutral-100">
                    {entry.host}:{entry.port}
                  </span>
                  {entry.keyType && (
                    <span className="rounded border border-edge bg-raised px-1.5 py-0.5 font-mono text-[10px] text-neutral-400">
                      {entry.keyType}
                    </span>
                  )}
                  <span className="text-[10px] text-weak">{entry.updatedAt}</span>
                </div>
                <div className="truncate font-mono text-[10.5px] text-neutral-400 select-text">
                  {entry.fingerprint}
                </div>
              </div>
              <div className="flex shrink-0 items-center gap-1">
                <button
                  type="button"
                  title={t("common.copy")}
                  onClick={() => {
                    void navigator.clipboard?.writeText(entry.fingerprint);
                    pushToast("success", t("common.copied"));
                  }}
                  className="rounded border border-edge bg-panel p-1 text-weak hover:bg-raised hover:text-neutral-100"
                >
                  <Copy size={11} />
                </button>
                <button
                  type="button"
                  title={t("knownHosts.delete")}
                  onClick={() => void removeOne(entry)}
                  className="rounded border border-edge bg-panel p-1 text-weak hover:border-danger/40 hover:text-danger"
                >
                  <Trash2 size={11} />
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
