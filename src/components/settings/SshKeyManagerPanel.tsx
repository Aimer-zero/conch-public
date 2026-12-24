import { useCallback, useEffect, useMemo, useState } from "react";
import { Award, Copy, Fingerprint, KeyRound, Plus, RefreshCw, Send, Shield, Trash2, X } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { KnownHostsCaEntry, SshHostCa, SshKeyInfo } from "../../lib/types";
import { useSessionStore } from "../../stores/sessions";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";
import { errMsg } from "../../lib/error";
import { useI18nStore, tr } from "../../lib/i18n";
import { KnownHostsManagerSection } from "./KnownHostsManagerSection";

const inputCls =
  "conch-input-glass mt-1.5 w-full rounded-md px-3 py-1.5 text-xs text-neutral-100 placeholder:text-weak disabled:opacity-50";
const btnCls = "ui-btn ui-btn-secondary";
const primaryBtnCls = "ui-btn ui-btn-primary";

function formatCertExpiry(unixSecs: number): string | null {
  if (!Number.isFinite(unixSecs) || unixSecs <= 0 || unixSecs >= 253_402_300_800) return null;
  const d = new Date(unixSecs * 1000);
  if (Number.isNaN(d.getTime())) return null;
  return `${d.toISOString().slice(0, 16).replace("T", " ")} UTC`;
}

export function SshKeyManagerPanel({ onBusy }: { onBusy?: (busy: boolean) => void }) {
  const en = useI18nStore((s) => s.locale) === "en";
  const tabs = useSessionStore((s) => s.tabs);
  const sshTabs = useMemo(() => tabs.filter((t) => t.kind === "ssh" && t.status === "open"), [tabs]);
  const pushToast = useToastStore((s) => s.push);

  const [keys, setKeys] = useState<SshKeyInfo[]>([]);
  const [hostCas, setHostCas] = useState<SshHostCa[]>([]);
  const [knownHostsCas, setKnownHostsCas] = useState<KnownHostsCaEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");

  const [genOpen, setGenOpen] = useState(false);
  const [genName, setGenName] = useState("id_ed25519_conch");
  const [genAlgo, setGenAlgo] = useState<"ed25519" | "rsa4096">("ed25519");
  const [genComment, setGenComment] = useState("");
  const [genPassphrase, setGenPassphrase] = useState("");

  const [caFormOpen, setCaFormOpen] = useState(false);
  const [caName, setCaName] = useState("");
  const [caPatterns, setCaPatterns] = useState("");
  const [caPublicKey, setCaPublicKey] = useState("");
  const [caMode, setCaMode] = useState<"cert-authority" | "revoked">("cert-authority");

  const [deployKeyPath, setDeployKeyPath] = useState<string | null>(null);
  const [deployTabId, setDeployTabId] = useState(sshTabs[0]?.id ?? "");

  useEffect(() => {
    onBusy?.(busy);
    return () => onBusy?.(false);
  }, [busy, onBusy]);

  useEffect(() => {
    if (!sshTabs.some((t) => t.id === deployTabId)) {
      setDeployTabId(sshTabs[0]?.id ?? "");
    }
  }, [sshTabs, deployTabId]);

  const reloadHostCas = useCallback(async () => {
    const tasks: Promise<void>[] = [];
    if (typeof ipc.sshHostCaList === "function") {
      tasks.push(
        Promise.resolve(ipc.sshHostCaList())
          .then((rows) => {
            setHostCas(Array.isArray(rows) ? rows : []);
          })
          .catch((e) => {
            setError(tr(en, "misc.hostCaLoadFailed", { error: errMsg(e) }));
          }),
      );
    }
    if (typeof ipc.sshKnownHostsCas === "function") {
      tasks.push(
        Promise.resolve(ipc.sshKnownHostsCas())
          .then((rows) => {
            setKnownHostsCas(Array.isArray(rows) ? rows : []);
          })
          .catch(() => {
            // Best-effort read of ~/.ssh/known_hosts
          }),
      );
    }
    if (tasks.length > 0) await Promise.all(tasks);
  }, [en]);

  const reload = useCallback(async () => {
    setLoading(true);
    setError("");
    try {
      const list = await ipc.sshKeyList();
      setKeys(Array.isArray(list) ? list : []);
    } catch (e) {
      setError(`${tr(en, "misc.failedToReadSshKeys")}${errMsg(e)}`);
    } finally {
      setLoading(false);
    }
    await reloadHostCas();
  }, [en, reloadHostCas]);

  useEffect(() => {
    void reload();
  }, [reload]);

  async function handleAddHostCa(e: React.FormEvent) {
    e.preventDefault();
    const patterns = caPatterns.trim();
    const publicKey = caPublicKey.trim();
    if (!patterns || !publicKey) {
      setError(tr(en, "misc.hostCaValidationRequired"));
      return;
    }
    if (typeof ipc.sshHostCaUpsert !== "function") return;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const saved = await ipc.sshHostCaUpsert({
        name: caName.trim(),
        patterns,
        publicKey,
        revoked: caMode === "revoked",
      });
      const label = saved.name || saved.patterns;
      setCaFormOpen(false);
      setCaName("");
      setCaPatterns("");
      setCaPublicKey("");
      setCaMode("cert-authority");
      const msg = tr(en, "misc.hostCaSaved", { label });
      setNotice(msg);
      pushToast("success", msg);
      await reloadHostCas();
    } catch (err) {
      setError(tr(en, "misc.hostCaSaveFailed", { error: errMsg(err) }));
    } finally {
      setBusy(false);
    }
  }

  async function handleDeleteHostCa(ca: SshHostCa) {
    if (typeof ipc.sshHostCaDelete !== "function") return;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await ipc.sshHostCaDelete(ca.id);
      const label = ca.name || ca.patterns;
      const msg = tr(en, "misc.hostCaDeleted", { label });
      setNotice(msg);
      pushToast("success", msg);
      await reloadHostCas();
    } catch (err) {
      setError(tr(en, "misc.hostCaDeleteFailed", { error: errMsg(err) }));
    } finally {
      setBusy(false);
    }
  }

  async function handleGenerate(e: React.FormEvent) {
    e.preventDefault();
    const trimmed = genName.trim();
    if (!trimmed || /[/\\\0]/.test(trimmed) || trimmed.includes("..")) {
      setError(tr(en, "misc.invalidKeyFilename"));
      return;
    }
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const created = await ipc.sshKeyGenerate(
        trimmed,
        genAlgo,
        genComment.trim(),
        genPassphrase === "" ? null : genPassphrase,
      );
      setGenOpen(false);
      setGenPassphrase("");
      const msg = tr(en, "misc.generatedKey", { name: created.name, keyType: created.key_type });
      setNotice(msg);
      pushToast("success", msg);
      await reload();
    } catch (err) {
      setError(`${tr(en, "misc.failedToGenerateKey")}${errMsg(err)}`);
    } finally {
      setBusy(false);
    }
  }

  async function handleCopyPublic(item: SshKeyInfo) {
    const pubPath = item.pub_path || `${item.path}.pub`;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const pub = await ipc.sshKeyReadPublic(pubPath);
      await navigator.clipboard.writeText(pub.trim());
      const msg = tr(en, "misc.copiedPublicKey", { name: item.name });
      setNotice(msg);
      pushToast("success", msg);
    } catch (err) {
      setError(`${tr(en, "misc.failedToCopyPublicKey")}${errMsg(err)}`);
    } finally {
      setBusy(false);
    }
  }

  async function handleDeploy(item: SshKeyInfo) {
    const target = sshTabs.find((t) => t.id === deployTabId);
    if (!target) {
      setError(tr(en, "misc.connectAnSshHostFirst"));
      return;
    }
    const pubPath = item.pub_path || `${item.path}.pub`;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const result = await ipc.sshKeyDeploy(target.sessionId, pubPath);
      const msg = result || tr(en, "misc.deployedTo", { name: item.name, title: target.title });
      setNotice(msg);
      pushToast("success", msg);
      setDeployKeyPath(null);
    } catch (err) {
      setError(`${tr(en, "misc.deployFailed")}${errMsg(err)}`);
    } finally {
      setBusy(false);
    }
  }

  return (
    <section aria-label={tr(en, "misc.sshKeyManagement")} className="space-y-4 text-xs">
      {/* Clean top action bar without duplicated description */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2">
          <KeyRound size={14} className="shrink-0 text-weak" aria-hidden="true" />
          <h3 className="text-xs font-semibold text-neutral-100">{tr(en, "misc.localSshKeys")}</h3>
          <span className="rounded-md border border-edge bg-raised px-1.5 py-0.5 font-mono text-[10px] text-weak tabular-nums">
            {keys.length}
          </span>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          <button type="button" disabled={loading || busy} onClick={() => void reload()} className={btnCls}>
            <RefreshCw size={12} className={loading ? "animate-spin" : ""} aria-hidden="true" />
            {tr(en, "common.refresh")}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              setGenOpen((v) => !v);
              setError("");
            }}
            className={primaryBtnCls}
          >
            <Plus size={12} aria-hidden="true" />
            {tr(en, "misc.generateKey")}
          </button>
        </div>
      </div>

      {genOpen && (
        <form
          aria-label={tr(en, "misc.generateSshKey")}
          onSubmit={(e) => void handleGenerate(e)}
          className="space-y-4 ui-card p-4"
        >
          <div className="flex items-center justify-between border-b border-edge pb-3">
            <h4 className="font-semibold text-neutral-100">{tr(en, "misc.newSshKeyPair")}</h4>
            <button
              type="button"
              aria-label={tr(en, "misc.closeGenerateForm")}
              onClick={() => setGenOpen(false)}
              className="rounded-md p-1 text-weak transition-colors hover:bg-raised hover:text-neutral-100"
            >
              <X size={13} aria-hidden="true" />
            </button>
          </div>
          <div className="grid gap-x-4 gap-y-3.5 sm:grid-cols-2">
            <label className="block">
              <span className="text-[11px] font-medium text-neutral-300">
                {tr(en, "misc.keyFilenameUnderSsh")}
              </span>
              <input
                aria-label={tr(en, "misc.keyFilename")}
                value={genName}
                disabled={busy}
                required
                onChange={(e) => setGenName(e.target.value)}
                placeholder="id_ed25519_conch"
                className={`${inputCls} font-mono`}
              />
            </label>
            <div className="block">
              <span className="block text-[11px] font-medium text-neutral-300">
                {tr(en, "misc.algorithm")}
              </span>
              <Select
                aria-label={tr(en, "misc.keyAlgorithm")}
                className="mt-1.5 w-full"
                value={genAlgo}
                disabled={busy}
                onValueChange={(v) => {
                  const next = v as "ed25519" | "rsa4096";
                  setGenAlgo(next);
                  if (genName === "id_ed25519_conch" && next === "rsa4096") setGenName("id_rsa_conch");
                  if (genName === "id_rsa_conch" && next === "ed25519") setGenName("id_ed25519_conch");
                }}
                options={[
                  { value: "ed25519", label: tr(en, "misc.ed25519Recommended") },
                  { value: "rsa4096", label: "RSA-4096" },
                ]}
              />
            </div>
            <label className="block">
              <span className="text-[11px] font-medium text-neutral-300">
                {tr(en, "misc.commentOptional")}
              </span>
              <input
                aria-label={tr(en, "misc.keyComment")}
                value={genComment}
                disabled={busy}
                onChange={(e) => setGenComment(e.target.value)}
                placeholder="ops@conch"
                className={inputCls}
              />
            </label>
            <label className="block">
              <span className="text-[11px] font-medium text-neutral-300">
                {tr(en, "misc.passphraseOptional")}
              </span>
              <input
                aria-label={tr(en, "misc.keyPassphrase")}
                type="password"
                autoComplete="new-password"
                value={genPassphrase}
                disabled={busy}
                onChange={(e) => setGenPassphrase(e.target.value)}
                placeholder={tr(en, "misc.leaveBlankForNoPassphrase")}
                className={inputCls}
              />
            </label>
          </div>
          <div className="flex justify-end gap-2 border-t border-edge pt-3">
            <button type="button" disabled={busy} onClick={() => setGenOpen(false)} className={btnCls}>
              {tr(en, "common.cancel")}
            </button>
            <button type="submit" disabled={busy || !genName.trim()} className={primaryBtnCls}>
              {busy ? tr(en, "common.generating") : tr(en, "misc.createKey")}
            </button>
          </div>
        </form>
      )}

      {error && (
        <p role="alert" className="rounded-lg border border-danger/30 bg-danger/12 px-3.5 py-2 text-danger">
          {error}
        </p>
      )}
      {notice && (
        <p role="status" className="rounded-lg border border-ok/30 bg-ok/12 px-3.5 py-2 text-ok">
          {notice}
        </p>
      )}

      {loading && keys.length === 0 ? (
        <div className="ui-card py-8 text-center text-weak">{tr(en, "misc.scanningSshKeys")}</div>
      ) : keys.length === 0 ? (
        <p className="ui-card px-4 py-8 text-center text-weak">{tr(en, "misc.noSshKeysFoundIn")}</p>
      ) : (
        <ul className="divide-y divide-edge overflow-hidden ui-card">
          {keys.map((item) => {
            const isDeploying = deployKeyPath === item.path;
            const hasPublic = !!item.pub_path;
            const isPpkV2 = item.format === "ppk-v2";
            const isPpkV3 = item.format === "ppk-v3";
            const certInfo = item.cert ?? null;
            const certExpired = Boolean(certInfo?.isExpired);
            const certExpiryText = certInfo ? formatCertExpiry(certInfo.validBefore) : null;
            return (
              <li key={item.path} className="space-y-3 px-4 py-3.5 transition-colors hover:bg-raised/35">
                <div className="flex flex-wrap items-start justify-between gap-4">
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="font-mono text-xs font-semibold text-neutral-100">{item.name}</span>
                      <span className="rounded border border-edge bg-raised px-1.5 py-0.5 font-mono text-[10px] uppercase text-neutral-300">
                        {item.key_type}
                      </span>
                      {(isPpkV2 || isPpkV3) && (
                        <span className="rounded border border-edge bg-raised px-1.5 py-0.5 font-mono text-[10px] font-medium text-neutral-300">
                          {isPpkV2 ? tr(en, "misc.formatPpkV2") : tr(en, "misc.formatPpkV3")}
                        </span>
                      )}
                      {item.is_fido && (
                        <span className="inline-flex items-center gap-1 rounded border border-white/[0.16] bg-raised px-1.5 py-0.5 font-mono text-[10px] font-medium text-neutral-200">
                          <KeyRound size={10} aria-hidden="true" />
                          {tr(en, "misc.fido2HardwareKey")}
                        </span>
                      )}
                      {(item.has_cert || certInfo) && (
                        <span
                          title={item.cert_path ?? undefined}
                          className={`inline-flex items-center gap-1 rounded-md border px-1.5 py-0.5 text-[10px] font-medium ${
                            certExpired
                              ? "border-danger/35 bg-danger/12 text-danger"
                              : "border-ok/30 bg-ok/12 text-ok"
                          }`}
                        >
                          <Award size={10} aria-hidden="true" />
                          {tr(en, "misc.opensshCert")}
                        </span>
                      )}
                      {certExpired && (
                        <span className="rounded border border-danger/35 bg-danger/12 px-1.5 py-0.5 text-[10px] font-medium text-danger">
                          {tr(en, "misc.certExpired")}
                        </span>
                      )}
                    </div>
                    <div className="flex items-center gap-1.5 font-mono text-[11px] text-neutral-300">
                      <Fingerprint size={12} className="shrink-0 text-weak" aria-hidden="true" />
                      <span className="break-all select-text" title={item.fingerprint}>
                        {item.fingerprint || tr(en, "misc.fingerprintUnavailable")}
                      </span>
                    </div>
                    {certInfo && (
                      <p className="truncate font-mono text-[10.5px] text-neutral-400">
                        {[
                          certInfo.keyId ? tr(en, "misc.certKeyId", { keyId: certInfo.keyId }) : null,
                          certInfo.principals.length > 0
                            ? tr(en, "misc.certPrincipals", { principals: certInfo.principals.join(", ") })
                            : null,
                          certExpiryText ? tr(en, "misc.certValidUntil", { date: certExpiryText }) : null,
                        ]
                          .filter(Boolean)
                          .join(" · ")}
                      </p>
                    )}
                    <p className="truncate font-mono text-[10.5px] text-weak/85" title={item.path}>
                      {item.path}
                      {item.comment ? ` · ${item.comment}` : ""}
                    </p>
                  </div>

                  <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                    <button
                      type="button"
                      disabled={busy || !hasPublic}
                      title={hasPublic ? tr(en, "misc.copyPublicKey") : tr(en, "misc.missingPubFile")}
                      onClick={() => void handleCopyPublic(item)}
                      className={btnCls}
                    >
                      <Copy size={12} aria-hidden="true" />
                      {tr(en, "misc.copyPublicKey2")}
                    </button>
                    <button
                      type="button"
                      disabled={busy || !hasPublic}
                      onClick={() => setDeployKeyPath(isDeploying ? null : item.path)}
                      className={`${btnCls} ${isDeploying ? "border-neutral-200/40 bg-raised text-neutral-100" : ""}`}
                    >
                      <Send size={12} aria-hidden="true" />
                      {tr(en, "misc.deployToHost")}
                    </button>
                  </div>
                </div>

                {isDeploying && (
                  <div className="flex flex-wrap items-center gap-2 rounded-md border border-edge bg-bg/70 px-3 py-2.5">
                    {sshTabs.length === 0 ? (
                      <span className="flex-1 text-weak">{tr(en, "misc.noConnectedSshHostsAvailable")}</span>
                    ) : (
                      <>
                        <Select
                          aria-label={tr(en, "misc.deployTargetSshHost")}
                          className="min-w-48 flex-1"
                          value={deployTabId}
                          disabled={busy}
                          onValueChange={setDeployTabId}
                          options={sshTabs.map((t) => ({ value: t.id, label: t.title }))}
                        />
                        <button
                          type="button"
                          disabled={busy || !deployTabId}
                          onClick={() => void handleDeploy(item)}
                          className={primaryBtnCls}
                        >
                          {tr(en, "misc.confirmDeploy")}
                        </button>
                      </>
                    )}
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => setDeployKeyPath(null)}
                      className={btnCls}
                    >
                      {tr(en, "common.cancel")}
                    </button>
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}

      {/* Host CA & Revoked Keys (@cert-authority / @revoked) */}
      <div aria-label={tr(en, "misc.hostCaSectionAria")} className="space-y-3 border-t border-edge pt-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2">
            <Shield size={14} className="shrink-0 text-weak" aria-hidden="true" />
            <h3 className="text-xs font-semibold text-neutral-100">{tr(en, "misc.hostCaSectionTitle")}</h3>
            <span className="rounded-md border border-edge bg-raised px-1.5 py-0.5 font-mono text-[10px] text-weak tabular-nums">
              {hostCas.length}
            </span>
          </div>
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              setCaFormOpen((v) => !v);
              setError("");
            }}
            className={btnCls}
          >
            <Plus size={12} aria-hidden="true" />
            {tr(en, "misc.addHostCa")}
          </button>
        </div>

        {caFormOpen && (
          <form
            aria-label={tr(en, "misc.addHostCa")}
            onSubmit={(e) => void handleAddHostCa(e)}
            className="space-y-3.5 ui-card p-4"
          >
            <div className="flex items-center justify-between border-b border-edge pb-2.5">
              <h4 className="font-semibold text-neutral-100">{tr(en, "misc.addHostCa")}</h4>
              <button
                type="button"
                aria-label={tr(en, "misc.closeHostCaForm")}
                onClick={() => setCaFormOpen(false)}
                className="rounded-md p-1 text-weak transition-colors hover:bg-raised hover:text-neutral-100"
              >
                <X size={13} aria-hidden="true" />
              </button>
            </div>
            <div className="grid gap-x-4 gap-y-3 sm:grid-cols-2">
              <label className="block">
                <span className="text-[11px] font-medium text-neutral-300">{tr(en, "misc.hostCaName")}</span>
                <input
                  aria-label={tr(en, "misc.hostCaNameLabel")}
                  value={caName}
                  disabled={busy}
                  onChange={(e) => setCaName(e.target.value)}
                  placeholder={tr(en, "misc.hostCaNamePlaceholder")}
                  className={inputCls}
                />
              </label>
              <div className="block">
                <span className="block text-[11px] font-medium text-neutral-300">
                  {tr(en, "misc.hostCaMode")}
                </span>
                <Select
                  aria-label={tr(en, "misc.hostCaMode")}
                  className="mt-1.5 w-full"
                  value={caMode}
                  disabled={busy}
                  onValueChange={(v) => setCaMode(v as "cert-authority" | "revoked")}
                  options={[
                    { value: "cert-authority", label: tr(en, "misc.hostCaModeCertAuthority") },
                    { value: "revoked", label: tr(en, "misc.hostCaModeRevoked") },
                  ]}
                />
              </div>
              <label className="block sm:col-span-2">
                <span className="text-[11px] font-medium text-neutral-300">
                  {tr(en, "misc.hostCaPatterns")}
                </span>
                <input
                  aria-label={tr(en, "misc.hostCaPatterns")}
                  value={caPatterns}
                  disabled={busy}
                  required
                  onChange={(e) => setCaPatterns(e.target.value)}
                  placeholder={tr(en, "misc.hostCaPatternsPlaceholder")}
                  className={`${inputCls} font-mono`}
                />
              </label>
              <label className="block sm:col-span-2">
                <span className="text-[11px] font-medium text-neutral-300">
                  {tr(en, "misc.hostCaPublicKey")}
                </span>
                <textarea
                  aria-label={tr(en, "misc.hostCaPublicKey")}
                  rows={2}
                  value={caPublicKey}
                  disabled={busy}
                  required
                  onChange={(e) => setCaPublicKey(e.target.value)}
                  placeholder={tr(en, "misc.hostCaPublicKeyPlaceholder")}
                  className={`${inputCls} resize-y font-mono`}
                />
              </label>
            </div>
            <div className="flex justify-end gap-2 border-t border-edge pt-3">
              <button type="button" disabled={busy} onClick={() => setCaFormOpen(false)} className={btnCls}>
                {tr(en, "common.cancel")}
              </button>
              <button
                type="submit"
                disabled={busy || !caPatterns.trim() || !caPublicKey.trim()}
                className={primaryBtnCls}
              >
                {tr(en, "misc.hostCaSave")}
              </button>
            </div>
          </form>
        )}

        {hostCas.length === 0 ? (
          <p className="ui-card px-4 py-5 text-center text-weak">{tr(en, "misc.hostCaEmpty")}</p>
        ) : (
          <ul className="divide-y divide-edge overflow-hidden ui-card">
            {hostCas.map((ca) => {
              const label = ca.name || ca.patterns;
              return (
                <li
                  key={ca.id}
                  className="flex flex-wrap items-start justify-between gap-3 px-4 py-3 transition-colors hover:bg-raised/35"
                >
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      {ca.name && <span className="text-xs font-semibold text-neutral-100">{ca.name}</span>}
                      <span
                        className={`rounded border px-1.5 py-0.5 font-mono text-[10px] font-medium ${
                          ca.revoked
                            ? "border-danger/35 bg-danger/12 text-danger"
                            : "border-ok/30 bg-ok/12 text-ok"
                        }`}
                      >
                        {ca.revoked ? tr(en, "misc.badgeRevoked") : tr(en, "misc.badgeCertAuthority")}
                      </span>
                      <span className="font-mono text-[11px] text-neutral-300">{ca.patterns}</span>
                    </div>
                    <div className="flex items-center gap-1.5 font-mono text-[11px] text-weak">
                      <Fingerprint size={12} className="shrink-0" aria-hidden="true" />
                      <span className="break-all select-text">{ca.fingerprint}</span>
                    </div>
                  </div>
                  <button
                    type="button"
                    disabled={busy}
                    aria-label={tr(en, "misc.hostCaDeleteAria", { label })}
                    onClick={() => void handleDeleteHostCa(ca)}
                    className={`${btnCls} hover:border-danger/45 hover:text-danger`}
                  >
                    <Trash2 size={12} aria-hidden="true" />
                    {tr(en, "misc.hostCaDelete")}
                  </button>
                </li>
              );
            })}
          </ul>
        )}

        {/* Read-only entries discovered from ~/.ssh/known_hosts */}
        <div className="space-y-2 pt-1">
          <div className="flex items-center gap-2 text-[11px] font-medium text-weak">
            <span>{tr(en, "misc.knownHostsCaHeading")}</span>
            {knownHostsCas.length > 0 && (
              <span className="rounded border border-edge bg-raised px-1.5 py-0.5 font-mono text-[10px] tabular-nums">
                {knownHostsCas.length}
              </span>
            )}
          </div>
          {knownHostsCas.length === 0 ? (
            <p className="text-[11px] text-weak/80">{tr(en, "misc.knownHostsCaEmpty")}</p>
          ) : (
            <ul className="divide-y divide-edge overflow-hidden rounded-lg border border-edge bg-bg/60">
              {knownHostsCas.map((entry) => {
                const isRevoked = entry.marker === "revoked";
                return (
                  <li
                    key={`${entry.source}:${entry.lineNumber}:${entry.fingerprint}`}
                    className="space-y-1 px-3.5 py-2.5"
                  >
                    <div className="flex flex-wrap items-center gap-2">
                      <span
                        className={`rounded border px-1.5 py-0.5 font-mono text-[10px] font-medium ${
                          isRevoked
                            ? "border-danger/35 bg-danger/12 text-danger"
                            : "border-ok/30 bg-ok/12 text-ok"
                        }`}
                      >
                        {isRevoked ? tr(en, "misc.badgeRevoked") : tr(en, "misc.badgeCertAuthority")}
                      </span>
                      <span className="font-mono text-[11px] text-neutral-200">{entry.patterns}</span>
                      <span className="rounded border border-edge bg-raised px-1.5 py-0.5 font-mono text-[10px] uppercase text-neutral-400">
                        {entry.algorithm}
                      </span>
                    </div>
                    <div className="flex items-center gap-1.5 font-mono text-[10.5px] text-neutral-400">
                      <Fingerprint size={11} className="shrink-0 text-weak" aria-hidden="true" />
                      <span className="break-all select-text">{entry.fingerprint}</span>
                    </div>
                    <p className="truncate font-mono text-[10px] text-weak/80">
                      {entry.source}:{entry.lineNumber}
                      {entry.comment ? ` · ${entry.comment}` : ""}
                    </p>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
        <div className="pt-2">
          <KnownHostsManagerSection />
        </div>
      </div>
    </section>
  );
}
