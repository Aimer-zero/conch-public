import { useState } from "react";
import { FolderOpen, Upload } from "lucide-react";
import { errMsg } from "../../lib/error";
import { useI18n } from "../../lib/i18n";
import { ipc, type ClientImportPreview, type ImportedHost } from "../../lib/ipc";

type ClientKind = "xshell" | "finalshell" | "termius" | "tabby";

const CLIENTS: { id: ClientKind; label: string; hintKey: string; supportsFolder: boolean }[] = [
  {
    id: "finalshell",
    label: "FinalShell",
    hintKey: "settings.importClientFinalShellHint",
    supportsFolder: true,
  },
  { id: "xshell", label: "Xshell", hintKey: "settings.importClientXshellHint", supportsFolder: true },
  { id: "termius", label: "Termius", hintKey: "settings.importClientTermiusHint", supportsFolder: false },
  { id: "tabby", label: "Tabby", hintKey: "settings.importClientTabbyHint", supportsFolder: false },
];

const buttonCls = "ui-btn ui-btn-secondary";
const primaryBtnCls = "ui-btn ui-btn-primary";

export function HostImportPanel({
  disabled,
  onBusy,
  onImported,
}: {
  disabled?: boolean;
  onBusy?: (busy: boolean) => void;
  onImported?: (message: string) => void;
}) {
  const { t } = useI18n();
  const [busy, setBusy] = useState(false);
  const [preview, setPreview] = useState<ClientImportPreview | null>(null);
  const [client, setClient] = useState(CLIENTS[0]);
  const [selected, setSelected] = useState<Record<number, boolean>>({});
  const [status, setStatus] = useState<{ kind: "ok" | "warn"; text: string } | null>(null);
  const [error, setError] = useState("");

  const setWorking = (next: boolean) => {
    setBusy(next);
    onBusy?.(next);
  };

  const pick = async (client: ClientKind, pickFolder: boolean) => {
    setWorking(true);
    setError("");
    setStatus(null);
    try {
      const res = await ipc.importClientPick(client, pickFolder);
      if (!res) return;
      setPreview(res);
      const next: Record<number, boolean> = {};
      res.entries.forEach((_, idx) => {
        next[idx] = true;
      });
      setSelected(next);
      if (!res.entries.length) {
        setStatus({
          kind: "warn",
          text: res.warnings.length
            ? res.warnings.join(t("settings.text"))
            : t("settings.importNoSessionsFound", { client }),
        });
      }
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setWorking(false);
    }
  };

  const chosenEntries: ImportedHost[] = preview ? preview.entries.filter((_, idx) => selected[idx]) : [];

  const commit = async () => {
    if (!chosenEntries.length) return;
    setWorking(true);
    setError("");
    try {
      const res = await ipc.importClientCommit(chosenEntries);
      const msg = res.skipped
        ? t("settings.importCommittedWithSkipped", { saved: res.saved, skipped: res.skipped })
        : t("settings.importCommitted", { saved: res.saved });
      setPreview(null);
      window.dispatchEvent(new Event("conch-hosts-changed"));
      if (onImported) {
        onImported(msg);
      } else {
        setStatus({ kind: "ok", text: msg });
      }
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setWorking(false);
    }
  };

  return (
    <section aria-label={t("settings.importClientSectionAria")} className="min-w-0">
      <h3 className="mb-2.5 text-sm font-semibold text-neutral-100">{t("settings.importClientHeading")}</h3>
      <div className="ui-card">
        <div
          role="group"
          aria-label={t("settings.importClientHeading")}
          className="flex flex-wrap gap-x-4 border-b border-edge px-4"
        >
          {CLIENTS.map((item) => (
            <button
              type="button"
              key={item.id}
              disabled={disabled || busy}
              aria-pressed={client.id === item.id}
              className={`border-b-2 px-0.5 py-2.5 text-xs font-medium disabled:opacity-50 ${client.id === item.id ? "border-neutral-200 text-neutral-100" : "border-transparent text-weak hover:text-neutral-200"}`}
              onClick={() => {
                if (client.id === item.id) return;
                setClient(item);
                setPreview(null);
                setSelected({});
                setError("");
                setStatus(null);
              }}
            >
              {item.label}
            </button>
          ))}
        </div>
        <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
          <p className="text-xs text-weak">{t(client.hintKey)}</p>
          <div className="flex gap-2">
            <button
              type="button"
              className={buttonCls}
              disabled={disabled || busy}
              onClick={() => void pick(client.id, false)}
            >
              <Upload size={13} aria-hidden="true" />
              {t("settings.importPickFile")}
            </button>
            {client.supportsFolder && (
              <button
                type="button"
                className={buttonCls}
                disabled={disabled || busy}
                onClick={() => void pick(client.id, true)}
              >
                <FolderOpen size={13} aria-hidden="true" />
                {t("settings.importPickFolder")}
              </button>
            )}
          </div>
        </div>
        {preview && preview.entries.length > 0 && (
          <div className="space-y-3 border-t border-edge bg-bg/40 p-4 text-xs">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="font-medium text-neutral-100">
                {t("settings.importPreviewSummary", {
                  client: preview.client,
                  total: preview.entries.length,
                  selected: chosenEntries.length,
                })}
              </span>
              <div className="flex items-center gap-2">
                <button type="button" disabled={busy} onClick={() => setPreview(null)} className={buttonCls}>
                  {t("common.cancel")}
                </button>
                <button
                  type="button"
                  disabled={busy || chosenEntries.length === 0}
                  onClick={() => void commit()}
                  className={primaryBtnCls}
                >
                  {t("settings.importConfirmCount", { count: chosenEntries.length })}
                </button>
              </div>
            </div>

            <ul className="max-h-48 divide-y divide-edge overflow-y-auto rounded-md border border-edge bg-bg">
              {preview.entries.map((entry, idx) => (
                <li key={`${entry.host}-${entry.port}-${idx}`}>
                  <label className="flex cursor-pointer items-center gap-2.5 px-3 py-2 transition-colors hover:bg-raised/35">
                    <input
                      type="checkbox"
                      checked={!!selected[idx]}
                      onChange={(e) => {
                        const checked = e.currentTarget.checked;
                        setSelected((cur) => ({ ...cur, [idx]: checked }));
                      }}
                    />
                    <span className="truncate font-mono text-[11px] text-neutral-200">
                      {entry.alias} · {entry.username}@{entry.host}:{entry.port}
                      {entry.groupName ? ` [${entry.groupName}]` : ""}
                    </span>
                  </label>
                </li>
              ))}
            </ul>

            {preview.warnings.length > 0 && (
              <p className="rounded-md border border-warn/30 bg-warn/12 px-3 py-2 text-[11px] text-warn">
                {preview.warnings.join(t("settings.text"))}
              </p>
            )}
          </div>
        )}

        {(status || error) && (
          <div className="space-y-2 border-t border-edge px-4 py-3">
            {status && (
              <p
                role="status"
                className={`rounded-lg border px-3.5 py-2 text-xs ${
                  status.kind === "warn"
                    ? "border-warn/30 bg-warn/12 text-warn"
                    : "border-ok/30 bg-ok/12 text-ok"
                }`}
              >
                {status.text}
              </p>
            )}
            {error && (
              <p
                role="alert"
                className="rounded-lg border border-danger/30 bg-danger/12 px-3.5 py-2 text-xs text-danger"
              >
                {error}
              </p>
            )}
          </div>
        )}
      </div>
    </section>
  );
}
