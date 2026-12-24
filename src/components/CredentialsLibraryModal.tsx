import { useEffect, useState } from "react";
import { KeyRound, Plus, ShieldCheck, Trash2, X } from "lucide-react";
import { useI18n } from "../lib/i18n";
import { useDialog } from "../lib/useDialog";
import { ipc } from "../lib/ipc";
import { shellParityIpc, type CredentialInput, type CredentialRecord } from "../lib/shellParityIpc";
import { useToastStore } from "../stores/toast";
import { Select } from "./Select";

const inputCls =
  "conch-input-glass h-8 w-full rounded-md px-2.5 text-xs text-neutral-100 placeholder:text-weak";

export function CredentialsLibraryPanel({ onChanged }: { onChanged?: (items: CredentialRecord[]) => void }) {
  const { t } = useI18n();
  const [items, setItems] = useState<CredentialRecord[]>([]);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [credType, setCredType] = useState<"password" | "key">("key");
  const [username, setUsername] = useState("root");
  const [keyPath, setKeyPath] = useState("");
  const [certPath, setCertPath] = useState("");
  const [password, setPassword] = useState("");
  const [passphrase, setPassphrase] = useState("");
  const [syncEnabled, setSyncEnabled] = useState(true);
  const [error, setError] = useState("");

  const load = async () => {
    setLoading(true);
    try {
      const list = await shellParityIpc.credentialList();
      setItems(list);
      onChanged?.(list);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void load();
  }, []);

  const resetForm = () => {
    setEditingId(null);
    setName("");
    setCredType("key");
    setUsername("root");
    setKeyPath("");
    setCertPath("");
    setPassword("");
    setPassphrase("");
    setSyncEnabled(true);
    setError("");
  };

  const handleEdit = (item: CredentialRecord) => {
    setEditingId(item.id);
    setName(item.name);
    setCredType(item.credentialType);
    setUsername(item.username);
    setKeyPath(item.keyPath);
    setCertPath(item.certificatePath);
    setPassword("");
    setPassphrase("");
    setSyncEnabled(item.syncEnabled);
    setError("");
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    setSaving(true);
    setError("");
    try {
      const input: CredentialInput = {
        ...(editingId ? { id: editingId } : {}),
        name: name.trim(),
        credentialType: credType,
        username: username.trim(),
        keyPath: credType === "key" ? keyPath.trim() : "",
        certificatePath: credType === "key" ? certPath.trim() : "",
        syncEnabled,
        password: credType === "password" && password ? password : null,
        passphrase: credType === "key" && passphrase ? passphrase : null,
      };
      await shellParityIpc.credentialSave(input);
      useToastStore.getState().push("success", t("shellParity.credentialSaved"));
      resetForm();
      await load();
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  };

  const handleDelete = async (id: string) => {
    try {
      await shellParityIpc.credentialDelete(id);
      useToastStore.getState().push("success", t("shellParity.credentialDeleted"));
      if (editingId === id) resetForm();
      await load();
    } catch (err) {
      setError(String(err));
    }
  };

  const pickKey = async () => {
    try {
      const picked = await ipc.hostPickKey(keyPath || null);
      if (picked) setKeyPath(picked);
    } catch {
      // ignore picker cancel
    }
  };

  return (
    <div className="grid grid-cols-1 gap-4 md:grid-cols-[minmax(0,1fr)_300px]">
      <div className="min-h-0 space-y-2">
        {loading ? (
          <p className="text-weak">{t("common.loading")}</p>
        ) : items.length === 0 ? (
          <div className="rounded-lg border border-edge bg-bg px-4 py-8 text-center text-weak">
            {t("shellParity.credentialEmpty")}
          </div>
        ) : (
          <div className="divide-y divide-edge overflow-hidden rounded-lg border border-edge bg-bg">
            {items.map((item) => (
              <div
                key={item.id}
                className={`flex items-center justify-between gap-2 px-3 py-2.5 transition-colors hover:bg-white/[0.02] ${
                  editingId === item.id ? "bg-white/[0.04]" : ""
                }`}
              >
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2">
                    <KeyRound size={12} className="shrink-0 text-neutral-400" aria-hidden="true" />
                    <span className="truncate font-medium text-neutral-100">{item.name}</span>
                    <span className="rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[10px] text-weak">
                      {item.credentialType}
                    </span>
                    {item.syncEnabled && (
                      <span className="inline-flex items-center gap-0.5 text-[10px] text-ok">
                        <ShieldCheck size={10} aria-hidden="true" />
                        E2EE
                      </span>
                    )}
                  </div>
                  <p className="mt-0.5 truncate font-mono text-[11px] text-weak">
                    {item.username || "—"}
                    {item.credentialType === "key" && item.keyPath ? ` · ${item.keyPath}` : ""}
                  </p>
                </div>
                <div className="flex shrink-0 items-center gap-1">
                  <button
                    type="button"
                    onClick={() => handleEdit(item)}
                    className="rounded border border-edge bg-panel px-2 py-1 text-[11px] text-neutral-300 hover:bg-raised"
                  >
                    {t("common.edit")}
                  </button>
                  <button
                    type="button"
                    aria-label={t("common.delete")}
                    onClick={() => void handleDelete(item.id)}
                    className="rounded border border-edge bg-panel p-1 text-weak hover:text-danger"
                  >
                    <Trash2 size={12} />
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}
      </div>

      <form
        onSubmit={(e) => void handleSubmit(e)}
        className="space-y-2.5 rounded-lg border border-edge bg-bg p-3"
      >
        <div className="flex items-center justify-between">
          <span className="font-medium text-neutral-100">
            {editingId ? t("common.edit") : t("shellParity.credentialNew")}
          </span>
          {editingId && (
            <button
              type="button"
              onClick={resetForm}
              className="text-[11px] text-weak hover:text-neutral-200"
            >
              {t("common.cancel")}
            </button>
          )}
        </div>
        <label className="block space-y-1">
          <span className="text-[11px] text-weak">{t("shellParity.credentialName")}</span>
          <input
            required
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="prod-bastion-ed25519"
            className={inputCls}
          />
        </label>
        <div className="grid grid-cols-2 gap-2">
          <label className="block space-y-1">
            <span className="text-[11px] text-weak">{t("shellParity.credentialType")}</span>
            <Select
              aria-label={t("shellParity.credentialType")}
              className="w-full"
              value={credType}
              onValueChange={(v) => setCredType(v as "password" | "key")}
              options={[
                { value: "key", label: t("hosts.privateKey") },
                { value: "password", label: t("common.password") },
              ]}
            />
          </label>
          <label className="block space-y-1">
            <span className="text-[11px] text-weak">{t("hosts.username")}</span>
            <input
              value={username}
              onChange={(e) => setUsername(e.target.value)}
              placeholder="root"
              className={`${inputCls} font-mono`}
            />
          </label>
        </div>

        {credType === "key" ? (
          <>
            <label className="block space-y-1">
              <span className="text-[11px] text-weak">{t("hosts.privateKeyFile")}</span>
              <div className="flex gap-1.5">
                <input
                  value={keyPath}
                  onChange={(e) => setKeyPath(e.target.value)}
                  placeholder="~/.ssh/id_ed25519"
                  className={`${inputCls} flex-1 font-mono`}
                />
                <button
                  type="button"
                  onClick={() => void pickKey()}
                  className="shrink-0 rounded-md border border-edge bg-panel px-2.5 text-[11px] text-neutral-200 hover:bg-raised"
                >
                  {t("hosts.browse")}
                </button>
              </div>
            </label>
            <label className="block space-y-1">
              <span className="text-[11px] text-weak">{t("hosts.opensshUserCert")}</span>
              <input
                value={certPath}
                onChange={(e) => setCertPath(e.target.value)}
                placeholder="~/.ssh/id_ed25519-cert.pub"
                className={`${inputCls} font-mono`}
              />
            </label>
            <label className="block space-y-1">
              <span className="text-[11px] text-weak">{t("common.password")} / Passphrase</span>
              <input
                type="password"
                value={passphrase}
                onChange={(e) => setPassphrase(e.target.value)}
                className={inputCls}
              />
            </label>
          </>
        ) : (
          <label className="block space-y-1">
            <span className="text-[11px] text-weak">{t("common.password")}</span>
            <input
              type="password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              className={inputCls}
            />
          </label>
        )}

        <label className="flex cursor-pointer items-center justify-between gap-2 pt-1 text-[11px] text-neutral-300">
          <span>{t("shellParity.credentialSync")}</span>
          <input
            type="checkbox"
            checked={syncEnabled}
            onChange={(e) => setSyncEnabled(e.target.checked)}
            className="conch-switch conch-switch-ok shrink-0"
          />
        </label>

        {error && (
          <p
            role="alert"
            className="rounded border border-danger/30 bg-danger/10 px-2 py-1.5 text-[11px] text-danger"
          >
            {error}
          </p>
        )}

        <button
          type="submit"
          disabled={saving || !name.trim()}
          className="inline-flex w-full items-center justify-center gap-1.5 rounded-md bg-neutral-100 px-3 py-1.5 text-xs font-medium text-bg hover:bg-white disabled:opacity-40"
        >
          <Plus size={12} aria-hidden="true" />
          {saving ? t("common.saving") : t("hosts.save")}
        </button>
      </form>
    </div>
  );
}

export function CredentialsLibraryModal({
  onClose,
  onChanged,
}: {
  onClose: () => void;
  onChanged?: (items: CredentialRecord[]) => void;
}) {
  const { t } = useI18n();
  const dialogRef = useDialog(onClose);
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 backdrop-blur-sm">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={t("shellParity.credentialsTitle")}
        tabIndex={-1}
        className="flex max-h-[85vh] w-[820px] max-w-full flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-2xl"
      >
        <div className="flex items-center justify-between border-b border-edge bg-sidebar px-4 py-3">
          <h2 className="text-sm font-semibold text-neutral-100">{t("shellParity.credentialsTitle")}</h2>
          <button
            type="button"
            onClick={onClose}
            aria-label={t("common.close")}
            className="rounded-md p-1.5 text-weak hover:bg-raised hover:text-neutral-100"
          >
            <X size={14} />
          </button>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto p-4">
          <CredentialsLibraryPanel onChanged={onChanged} />
        </div>
      </div>
    </div>
  );
}
