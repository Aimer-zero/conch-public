import { useCallback, useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  Archive,
  ArrowRight,
  Check,
  ClipboardCheck,
  Cloud,
  CloudDownload,
  CloudUpload,
  Download,
  Eye,
  EyeOff,
  FolderSync,
  GitBranch,
  Globe,
  KeyRound,
  Lock,
  Save,
  ShieldCheck,
  Upload,
  X,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import { shellParityIpc, type WebdavRecordSummary } from "../../lib/shellParityIpc";
import { ultimateParityIpc } from "../../lib/ultimateParityIpc";
import { errMsg } from "../../lib/error";
import { useI18n, tr } from "../../lib/i18n";
import type {
  VaultMergeStrategy,
  VaultSyncBackend,
  VaultSyncConfig,
  VaultSyncConfigInput,
  VaultSyncSummary,
} from "../../lib/types";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";

export type PassphraseStrengthLevel = "empty" | "weak" | "medium" | "strong";

export interface PassphraseStrength {
  level: PassphraseStrengthLevel;
  score: 0 | 1 | 2 | 3;
  meetsMin: boolean;
}

export function evaluatePassphraseStrength(passphrase: string): PassphraseStrength {
  if (!passphrase) return { level: "empty", score: 0, meetsMin: false };
  const meetsMin = passphrase.length >= 8;
  if (!meetsMin) return { level: "weak", score: 1, meetsMin: false };

  let classes = 0;
  if (/[a-z]/.test(passphrase)) classes += 1;
  if (/[A-Z]/.test(passphrase)) classes += 1;
  if (/[0-9]/.test(passphrase)) classes += 1;
  if (/[^A-Za-z0-9]/.test(passphrase)) classes += 1;

  if ((passphrase.length >= 12 && classes >= 3) || (passphrase.length >= 16 && classes >= 2)) {
    return { level: "strong", score: 3, meetsMin: true };
  }
  if (classes >= 2 || passphrase.length >= 12) {
    return { level: "medium", score: 2, meetsMin: true };
  }
  return { level: "weak", score: 1, meetsMin: true };
}

const DEFAULT_CONFIG: VaultSyncConfig = {
  backend: "none",
  folderPath: "",
  gitRepoPath: "",
  gitBranch: "main",
  webdavUrl: "",
  webdavUsername: "",
  hasWebdavPassword: false,
  includeCredentials: false,
  lastSyncAt: null,
  lastSyncStatus: "",
  lastDeviceId: "",
};

const inputCls =
  "conch-input-glass w-full rounded-md px-3 py-1.5 text-xs text-neutral-100 placeholder:text-weak disabled:opacity-50";
const secondaryBtnCls = "ui-btn ui-btn-secondary";
const primaryBtnCls = "ui-btn ui-btn-primary";

function formatSyncTimestamp(ts: number | null, en: boolean): string {
  if (!ts || !Number.isFinite(ts)) return tr(en, "vault.neverSynced");
  const ms = ts < 1_000_000_000_000 ? ts * 1000 : ts;
  return new Date(ms).toLocaleString();
}

interface Props {
  locked?: boolean;
  onBusy?: (busy: boolean) => void;
  onImported?: () => void;
  onOpenLocalBackup?: () => void;
}

export function VaultSyncPanel({ locked = false, onBusy, onImported, onOpenLocalBackup }: Props) {
  const { t, en } = useI18n();
  const pushToast = useToastStore((s) => s.push);

  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);

  // Master passphrase (memory only, never persisted)
  const [passphrase, setPassphrase] = useState("");
  const [showPassphrase, setShowPassphrase] = useState(false);
  const [includeCredentials, setIncludeCredentials] = useState(false);
  const [mergeStrategy, setMergeStrategy] = useState<VaultMergeStrategy>("merge_prefer_remote");

  // Cross-device sync config
  const [backend, setBackend] = useState<VaultSyncBackend>("none");
  const [folderPath, setFolderPath] = useState("");
  const [gitRepoPath, setGitRepoPath] = useState("");
  const [gitBranch, setGitBranch] = useState("main");
  const [webdavUrl, setWebdavUrl] = useState("");
  const [webdavUsername, setWebdavUsername] = useState("");
  const [webdavPassword, setWebdavPassword] = useState("");
  const [webdavTestBusy, setWebdavTestBusy] = useState(false);
  const [webdavTestMsg, setWebdavTestMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [webdavRecords, setWebdavRecords] = useState<WebdavRecordSummary[] | null>(null);
  const [hasWebdavPassword, setHasWebdavPassword] = useState(false);
  const [lastSyncAt, setLastSyncAt] = useState<number | null>(null);
  const [lastSyncStatus, setLastSyncStatus] = useState("");
  const [lastDeviceId, setLastDeviceId] = useState("");

  // Feedback & summary
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [summary, setSummary] = useState<VaultSyncSummary | null>(null);

  useEffect(() => {
    onBusy?.(busy);
    return () => onBusy?.(false);
  }, [busy, onBusy]);

  const applyConfig = useCallback((cfg: VaultSyncConfig | null | undefined) => {
    const next = cfg ? { ...DEFAULT_CONFIG, ...cfg } : DEFAULT_CONFIG;
    setBackend(next.backend);
    setFolderPath(next.folderPath ?? "");
    setGitRepoPath(next.gitRepoPath ?? "");
    setGitBranch(next.gitBranch || "main");
    setWebdavUrl(next.webdavUrl ?? "");
    setWebdavUsername(next.webdavUsername ?? "");
    setHasWebdavPassword(Boolean(next.hasWebdavPassword));
    setIncludeCredentials(Boolean(next.includeCredentials));
    setLastSyncAt(next.lastSyncAt ?? null);
    setLastSyncStatus(next.lastSyncStatus ?? "");
    setLastDeviceId(next.lastDeviceId ?? "");
  }, []);

  const loadConfig = useCallback(async () => {
    setLoading(true);
    try {
      const cfg = await ipc.vaultSyncConfigGet();
      applyConfig(cfg);
    } catch (e) {
      setError(`${t("vault.failedToLoadSyncConfiguration")}${errMsg(e)}`);
    } finally {
      setLoading(false);
    }
  }, [applyConfig, en]);

  useEffect(() => {
    void loadConfig();
  }, [loadConfig]);

  const strength = useMemo(() => evaluatePassphraseStrength(passphrase), [passphrase]);
  const disabled = busy || locked;
  const canEncrypt = !disabled && strength.meetsMin;
  const canDecrypt = !disabled && passphrase.length > 0;
  const syncConfigured = backend !== "none";

  const strengthLabel = useMemo(() => {
    if (strength.level === "strong") return t("vault.strong");
    if (strength.level === "medium") return t("vault.medium");
    if (strength.level === "weak") return t("vault.weak");
    return t("vault.notSet");
  }, [en, strength.level]);

  const strengthTextCls =
    strength.level === "strong"
      ? "text-ok"
      : strength.level === "medium"
        ? "text-warn"
        : strength.level === "weak"
          ? "text-danger"
          : "text-weak";

  async function runAction(task: () => Promise<void>) {
    if (busy || locked) return;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await task();
    } catch (e) {
      const msg = errMsg(e);
      setError(msg);
      pushToast("error", msg);
    } finally {
      setBusy(false);
    }
  }

  const handleExport = () => {
    if (!strength.meetsMin) {
      setError(t("vault.masterPassphraseMustBeAt"));
      return;
    }
    void runAction(async () => {
      const path = await ipc.vaultExportEncrypted(passphrase, includeCredentials);
      if (!path) return;
      const msg = t("vault.encryptedVaultExportedTo", { path });
      setNotice(msg);
      pushToast("success", msg);
    });
  };

  const handleImport = () => {
    if (!passphrase) {
      setError(t("vault.enterTheMasterPassphraseTo"));
      return;
    }
    void runAction(async () => {
      const res = await ipc.vaultImportEncrypted(passphrase, mergeStrategy);
      if (!res) return;
      setSummary(res);
      const msg = res.message || t("vault.encryptedVaultImported");
      setNotice(msg);
      pushToast("success", msg);
      if (mergeStrategy !== "preview") {
        window.dispatchEvent(new Event("conch-hosts-changed"));
        onImported?.();
      }
    });
  };

  const handleSaveConfig = (e: React.FormEvent) => {
    e.preventDefault();
    void runAction(async () => {
      const input: VaultSyncConfigInput = {
        backend,
        folderPath: folderPath.trim(),
        gitRepoPath: gitRepoPath.trim(),
        gitBranch: gitBranch.trim() || "main",
        webdavUrl: webdavUrl.trim(),
        webdavUsername: webdavUsername.trim(),
        ...(webdavPassword ? { webdavPassword } : {}),
        includeCredentials,
      };
      const saved = await ipc.vaultSyncConfigSave(input);
      applyConfig(saved);
      setWebdavPassword("");
      const msg = t("vault.crossDeviceSyncConfigurationSaved");
      setNotice(msg);
      pushToast("success", msg);
    });
  };

  const handleSyncPush = () => {
    if (!strength.meetsMin) {
      setError(t("vault.masterPassphraseMustBeAt2"));
      return;
    }
    void runAction(async () => {
      const res = await ipc.vaultSyncPush(passphrase);
      if (res) {
        setSummary(res);
        const msg = res.message || t("vault.encryptedVaultPushed");
        setNotice(msg);
        pushToast("success", msg);
      }
      const cfg = await ipc.vaultSyncConfigGet().catch(() => null);
      if (cfg) applyConfig(cfg);
    });
  };

  const handleSyncPull = () => {
    if (!passphrase) {
      setError(t("vault.enterTheMasterPassphraseTo2"));
      return;
    }
    void runAction(async () => {
      const res = await ipc.vaultSyncPull(passphrase, mergeStrategy);
      if (res) {
        setSummary(res);
        const msg = res.message || t("vault.encryptedVaultPulledAndMerged");
        setNotice(msg);
        pushToast("success", msg);
        if (mergeStrategy !== "preview") {
          window.dispatchEvent(new Event("conch-hosts-changed"));
          onImported?.();
        }
      }
      const cfg = await ipc.vaultSyncConfigGet().catch(() => null);
      if (cfg) applyConfig(cfg);
    });
  };

  const summaryStats = summary
    ? [
        { label: t("vault.hostsAdded"), value: summary.hostsAdded },
        { label: t("vault.hostsUpdated"), value: summary.hostsUpdated },
        { label: t("vault.tunnelsMerged"), value: summary.tunnelsMerged },
        { label: t("vault.runbooksMerged"), value: summary.runbooksMerged },
        { label: t("vault.jobsMerged"), value: summary.jobsMerged },
        { label: t("vault.settingsMerged"), value: summary.settingsMerged },
        { label: t("vault.credentialsRestored"), value: summary.credentialsRestored },
      ]
    : [];

  const backendBadgeLabel = useMemo(() => {
    if (backend === "folder") return t("vault.folderIcloud");
    if (backend === "git") return t("vault.gitRepo");
    if (backend === "webdav") return "WebDAV";
    return t("vault.offlineSnapshotOnly");
  }, [backend, en]);

  return (
    <div className="space-y-4 text-xs">
      {/* Top Status & Mode Overview Strip */}
      <div className="flex flex-wrap items-center justify-between gap-3 ui-card px-4 py-2.5">
        <div className="flex flex-wrap items-center gap-2 text-[11px]">
          <span
            className={`inline-flex items-center gap-1.5 rounded-md border px-2 py-0.5 font-medium ${syncConfigured ? "border-ok/30 bg-ok/12 text-ok" : "border-edge bg-raised text-neutral-300"}`}
          >
            <span
              aria-hidden="true"
              className={`h-1.5 w-1.5 rounded-full ${syncConfigured ? "bg-ok" : "bg-neutral-500"}`}
            />
            {backendBadgeLabel}
          </span>
          <span className="inline-flex items-center gap-1 rounded-md border border-edge bg-bg px-2 py-0.5 text-weak">
            <KeyRound size={10} aria-hidden="true" />
            {includeCredentials ? t("vault.keychainSecretsIncluded") : t("vault.metadataOnlyOptInSecrets")}
          </span>
        </div>
        {onOpenLocalBackup && (
          <button
            type="button"
            onClick={onOpenLocalBackup}
            className="inline-flex items-center gap-1 rounded-md border border-edge bg-raised/60 px-2.5 py-1 text-[11px] text-neutral-300 transition-colors hover:border-white/[0.18] hover:bg-raised hover:text-neutral-100"
          >
            <span>{t("vault.plainTextJsonBackup")}</span>
            <ArrowRight size={11} aria-hidden="true" />
          </button>
        )}
      </div>

      {/* 1. Passphrase & Zero-Knowledge Security Card */}
      <section aria-label={t("vault.masterPassphraseZeroKnowledgeSecurit")} className="space-y-4 ui-card p-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex min-w-0 flex-1 items-center gap-2">
            <ShieldCheck size={14} className="shrink-0 text-weak" aria-hidden="true" />

            <h3 className="text-xs font-semibold text-neutral-100">
              {t("vault.zeroKnowledgeMasterPassphrase")}
            </h3>
          </div>
          <span className="shrink-0 rounded-md border border-edge bg-raised px-2 py-0.5 font-mono text-[10px] font-medium text-neutral-300">
            E2EE · AES-256-GCM
          </span>
        </div>

        <div className="space-y-3 border-t border-edge pt-3.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <label htmlFor="vault-master-passphrase" className="font-medium text-neutral-200">
              {t("vault.masterPassphrase")}
            </label>
            <div className="flex items-center gap-2 text-[11px]">
              <span className="text-weak">{t("vault.strength")}</span>
              <span data-testid="passphrase-strength-label" className={`font-medium ${strengthTextCls}`}>
                {strengthLabel}
              </span>
            </div>
          </div>

          <div className="relative flex items-center">
            <Lock size={13} className="pointer-events-none absolute left-2.5 text-weak" aria-hidden="true" />
            <input
              id="vault-master-passphrase"
              aria-label={t("vault.masterPassphrase")}
              type={showPassphrase ? "text" : "password"}
              autoComplete="new-password"
              value={passphrase}
              disabled={disabled}
              onChange={(e) => {
                setPassphrase(e.target.value);
                setError("");
              }}
              placeholder={t("vault.enterAtLeast8Characters")}
              className={`${inputCls} pl-8 pr-9 font-mono`}
            />
            <button
              type="button"
              aria-label={showPassphrase ? t("vault.hidePassphrase") : t("vault.showPassphrase")}
              aria-pressed={showPassphrase}
              disabled={disabled}
              onClick={() => setShowPassphrase((v) => !v)}
              className="absolute right-2 rounded p-1 text-weak transition-colors hover:bg-raised hover:text-neutral-100 disabled:opacity-40"
            >
              {showPassphrase ? (
                <EyeOff size={13} aria-hidden="true" />
              ) : (
                <Eye size={13} aria-hidden="true" />
              )}
            </button>
          </div>

          {/* 3-segment live strength meter */}
          <div className="grid grid-cols-3 gap-1.5" aria-label={t("vault.passphraseStrengthMeter")}>
            {[1, 2, 3].map((step) => {
              const active = strength.score >= step;
              const barCls = !active
                ? "bg-raised"
                : strength.level === "strong"
                  ? "bg-ok"
                  : strength.level === "medium"
                    ? "bg-warn"
                    : "bg-danger";
              return <span key={step} className={`h-1.5 rounded-full transition-colors ${barCls}`} />;
            })}
          </div>

          {passphrase.length > 0 && !strength.meetsMin && (
            <p className="text-[11px] text-warn">{t("vault.atLeast8CharactersAre")}</p>
          )}
        </div>

        <label
          title={t("vault.optInEncryptsSshPasswords")}
          className="flex cursor-pointer items-center justify-between gap-4 border-t border-edge pt-3.5 text-xs"
        >
          <span className="font-medium text-neutral-100">{t("vault.includeOsKeychainCredentials")}</span>
          <input
            type="checkbox"
            className="conch-switch conch-switch-ok shrink-0"
            checked={includeCredentials}
            disabled={disabled}
            onChange={(e) => setIncludeCredentials(e.target.checked)}
          />
        </label>
      </section>

      {/* 2. Manual Encrypted Vault (.conchvault) Card */}
      <section aria-label={t("vault.manualEncryptedVaultConchvault")} className="space-y-4 ui-card p-4">
        <div className="flex items-center gap-2">
          <Archive size={14} className="shrink-0 text-weak" aria-hidden="true" />

          <h3 className="text-xs font-semibold text-neutral-100">
            {t("vault.manualEncryptedVaultConchvault")}
          </h3>
        </div>

        <div className="grid gap-4 border-t border-edge pt-3.5 sm:grid-cols-2 sm:items-end">
          <div className="space-y-1.5">
            <span className="block text-[11px] font-medium text-neutral-300">
              {t("vault.mergeStrategyImportPull")}
            </span>
            <Select
              aria-label={t("vault.mergeStrategy")}
              className="w-full"
              value={mergeStrategy}
              disabled={disabled}
              onValueChange={(v) => setMergeStrategy(v as VaultMergeStrategy)}
              options={[
                { value: "merge_prefer_remote", label: t("vault.mergePreferRemote") },
                { value: "merge_prefer_local", label: t("vault.mergePreferLocal") },
                { value: "preview", label: t("vault.previewDiffOnly") },
              ]}
            />
          </div>

          <div className="flex flex-wrap items-center gap-2 sm:justify-end">
            <button type="button" className={primaryBtnCls} disabled={!canEncrypt} onClick={handleExport}>
              <Download size={13} aria-hidden="true" />
              {t("vault.exportEncryptedVaultConchvault")}
            </button>
            <button type="button" className={secondaryBtnCls} disabled={!canDecrypt} onClick={handleImport}>
              <Upload size={13} aria-hidden="true" />
              {t("vault.importEncryptedVault")}
            </button>
          </div>
        </div>
      </section>

      {/* 3. Cross-Device Sync Card */}
      <section aria-label={t("vault.crossDeviceSync")} className="space-y-4 ui-card p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Cloud size={14} className="shrink-0 text-weak" aria-hidden="true" />

            <h3 className="text-xs font-semibold text-neutral-100">{t("vault.crossDeviceEncryptedSync")}</h3>
          </div>
          {loading && <span className="text-[11px] text-weak">{t("common.loading2")}</span>}
        </div>

        <form onSubmit={handleSaveConfig} className="space-y-3.5">
          <div className="space-y-1.5">
            <span className="block text-[11px] font-medium text-neutral-300">{t("vault.syncBackend")}</span>
            <Select
              aria-label={t("vault.syncBackend")}
              className="w-full"
              value={backend}
              disabled={disabled}
              onValueChange={(v) => setBackend(v as VaultSyncBackend)}
              options={[
                { value: "none", label: t("vault.disabled2") },
                { value: "folder", label: t("vault.localFolderIcloudDrive") },
                { value: "git", label: t("vault.gitSyncRepository") },
                { value: "webdav", label: t("vault.webdavServer") },
              ]}
            />
          </div>

          {backend === "folder" && (
            <label className="block space-y-1.5">
              <span className="inline-flex items-center gap-1.5 font-medium text-neutral-200">
                <FolderSync size={13} className="text-weak" aria-hidden="true" />
                {t("vault.syncFolderPath")}
              </span>
              <input
                aria-label={t("vault.syncFolderPath")}
                className={`${inputCls} font-mono`}
                value={folderPath}
                disabled={disabled}
                onChange={(e) => setFolderPath(e.target.value)}
                placeholder="~/Library/Mobile Documents/com~apple~CloudDocs/Conch"
              />
            </label>
          )}

          {backend === "git" && (
            <div className="grid gap-3.5 sm:grid-cols-3">
              <label className="block space-y-1.5 sm:col-span-2">
                <span className="inline-flex items-center gap-1.5 font-medium text-neutral-200">
                  <GitBranch size={13} className="text-weak" aria-hidden="true" />
                  {t("vault.gitRepositoryPath")}
                </span>
                <input
                  aria-label={t("vault.gitRepositoryPath")}
                  className={`${inputCls} font-mono`}
                  value={gitRepoPath}
                  disabled={disabled}
                  onChange={(e) => setGitRepoPath(e.target.value)}
                  placeholder="~/conch-vault-sync"
                />
              </label>
              <label className="block space-y-1.5">
                <span className="block font-medium text-neutral-200">{t("vault.gitBranch")}</span>
                <input
                  aria-label={t("vault.gitBranch")}
                  className={`${inputCls} font-mono`}
                  value={gitBranch}
                  disabled={disabled}
                  onChange={(e) => setGitBranch(e.target.value)}
                  placeholder="main"
                />
              </label>
            </div>
          )}

          {backend === "webdav" && (
            <div className="grid gap-3.5 sm:grid-cols-2">
              <label className="block space-y-1.5 sm:col-span-2">
                <span className="inline-flex items-center gap-1.5 font-medium text-neutral-200">
                  <Globe size={13} className="text-weak" aria-hidden="true" />
                  {t("vault.webdavUrl")}
                </span>
                <input
                  aria-label={t("vault.webdavUrl")}
                  type="url"
                  className={`${inputCls} font-mono`}
                  value={webdavUrl}
                  disabled={disabled}
                  onChange={(e) => setWebdavUrl(e.target.value)}
                  placeholder="https://dav.example.com/remote.php/dav/files/ops/conch/"
                />
              </label>
              <label className="block space-y-1.5">
                <span className="block font-medium text-neutral-200">{t("vault.webdavUsername")}</span>
                <input
                  aria-label={t("vault.webdavUsername")}
                  className={inputCls}
                  value={webdavUsername}
                  disabled={disabled}
                  onChange={(e) => setWebdavUsername(e.target.value)}
                  placeholder="ops@example.com"
                />
              </label>
              <label className="block space-y-1.5">
                <span className="flex items-center justify-between gap-2 font-medium text-neutral-200">
                  <span>{t("vault.webdavPassword")}</span>
                  {hasWebdavPassword && (
                    <span className="inline-flex items-center gap-1 rounded-md border border-ok/30 bg-ok/12 px-1.5 py-0.5 text-[10px] font-medium text-ok">
                      <KeyRound size={10} aria-hidden="true" />
                      {t("vault.storedInOsKeychain")}
                    </span>
                  )}
                </span>
                <input
                  aria-label={t("vault.webdavPassword")}
                  type="password"
                  autoComplete="new-password"
                  className={`${inputCls} font-mono`}
                  value={webdavPassword}
                  disabled={disabled}
                  onChange={(e) => setWebdavPassword(e.target.value)}
                  placeholder={
                    hasWebdavPassword ? t("vault.leaveBlankToKeepStored") : t("vault.enterPasswordOrAppToken")
                  }
                />
              </label>
              <div className="sm:col-span-2 flex flex-wrap items-center gap-2 pt-1">
                <button
                  type="button"
                  className={secondaryBtnCls}
                  disabled={disabled || webdavTestBusy || !webdavUrl.trim()}
                  onClick={() => {
                    setWebdavTestBusy(true);
                    setWebdavTestMsg(null);
                    void shellParityIpc
                      .vaultWebdavTest(
                        webdavUrl.trim(),
                        webdavUsername.trim() || undefined,
                        webdavPassword || undefined,
                      )
                      .then((msg) => setWebdavTestMsg({ ok: true, text: msg }))
                      .catch((e) => setWebdavTestMsg({ ok: false, text: String(e) }))
                      .finally(() => setWebdavTestBusy(false));
                  }}
                >
                  {t("shellParity.webdavTest")}
                </button>
                <button
                  type="button"
                  className={secondaryBtnCls}
                  disabled={disabled || webdavTestBusy}
                  onClick={() => {
                    setWebdavTestBusy(true);
                    void shellParityIpc
                      .vaultWebdavList()
                      .then((list) => setWebdavRecords(list))
                      .catch((e) => setWebdavTestMsg({ ok: false, text: String(e) }))
                      .finally(() => setWebdavTestBusy(false));
                  }}
                >
                  {t("shellParity.webdavList")}
                </button>
                {webdavTestMsg && (
                  <span
                    role="status"
                    className={`text-[11px] ${webdavTestMsg.ok ? "text-ok" : "text-danger"}`}
                  >
                    {webdavTestMsg.text}
                  </span>
                )}
              </div>
              {webdavRecords !== null && (
                <div className="sm:col-span-2 rounded-md border border-edge bg-bg p-2.5 text-[11px]">
                  {webdavRecords.length === 0 ? (
                    <p className="text-weak">{t("shellParity.webdavRecordsEmpty")}</p>
                  ) : (
                    <ul className="space-y-1.5 font-mono text-neutral-200">
                      {webdavRecords.map((rec) => (
                        <li key={rec.href} className="flex items-center justify-between gap-2">
                          <span className="min-w-0 flex-1 truncate">{rec.name}</span>
                          <span className="shrink-0 text-[10px] text-weak">
                            {rec.sizeBytes != null ? `${rec.sizeBytes} B` : ""}
                            {rec.lastModified ? ` · ${rec.lastModified}` : ""}
                          </span>
                          <button
                            type="button"
                            disabled={!canEncrypt || disabled}
                            onClick={async () => {
                              try {
                                const res = await ultimateParityIpc.vaultWebdavPullRecord(
                                  rec.name,
                                  passphrase,
                                  mergeStrategy,
                                );
                                setSummary(res);
                                if (mergeStrategy !== "preview") {
                                  window.dispatchEvent(new Event("conch-hosts-changed"));
                                  onImported?.();
                                  await loadConfig();
                                }
                                pushToast(
                                  "success",
                                  res.message || t("vault.webdavRestored", { name: rec.name }),
                                );
                              } catch (e) {
                                pushToast("error", String(e));
                              }
                            }}
                            className="rounded border border-edge bg-panel px-1.5 py-0.5 font-sans text-[10px] text-neutral-200 hover:bg-raised disabled:opacity-40"
                          >
                            {t("vault.webdavRestore")}
                          </button>
                          <button
                            type="button"
                            disabled={disabled}
                            onClick={async () => {
                              try {
                                await ultimateParityIpc.vaultWebdavDeleteRecord(rec.name);
                                setWebdavRecords((prev) =>
                                  prev ? prev.filter((item) => item.href !== rec.href) : prev,
                                );
                                pushToast("success", t("vault.webdavDeleted", { name: rec.name }));
                              } catch (e) {
                                pushToast("error", String(e));
                              }
                            }}
                            className="rounded border border-danger/30 bg-danger/10 px-1.5 py-0.5 font-sans text-[10px] text-danger hover:bg-danger/20 disabled:opacity-40"
                          >
                            {t("vault.webdavDelete")}
                          </button>
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
              )}
            </div>
          )}

          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-edge pt-3.5">
            <div className="flex flex-wrap items-center gap-2">
              <button type="submit" className={secondaryBtnCls} disabled={disabled}>
                <Save size={13} aria-hidden="true" />
                {t("vault.saveSyncConfig")}
              </button>
              <button
                type="button"
                className={primaryBtnCls}
                disabled={!canEncrypt || !syncConfigured}
                onClick={handleSyncPush}
              >
                <CloudUpload size={13} aria-hidden="true" />
                {t("vault.encryptPushNow")}
              </button>
              <button
                type="button"
                className={secondaryBtnCls}
                disabled={!canDecrypt || !syncConfigured}
                onClick={handleSyncPull}
              >
                <CloudDownload size={13} aria-hidden="true" />
                {t("vault.pullMergeNow")}
              </button>
            </div>
          </div>
        </form>

        {/* Last Sync Status & Device ID Strip */}
        <dl className="grid gap-4 border-t border-edge pt-3.5 text-[11px] sm:grid-cols-3">
          <div className="min-w-0">
            <dt className="text-weak">{t("vault.lastSyncTime")}</dt>
            <dd className="mt-1 truncate font-mono text-neutral-200">
              {formatSyncTimestamp(lastSyncAt, en)}
            </dd>
          </div>
          <div className="min-w-0">
            <dt className="text-weak">{t("vault.lastSyncStatus")}</dt>
            <dd className="mt-1 truncate text-neutral-200">{lastSyncStatus || t("vault.idle")}</dd>
          </div>
          <div className="min-w-0">
            <dt className="text-weak">{t("vault.deviceId")}</dt>
            <dd
              className="mt-1 truncate font-mono text-neutral-200 select-text"
              title={lastDeviceId || undefined}
            >
              {lastDeviceId || "—"}
            </dd>
          </div>
        </dl>
      </section>

      {/* Inline Status / Error Feedback */}
      {notice && (
        <p role="status" className="rounded-lg border border-ok/30 bg-ok/12 px-3.5 py-2 text-xs text-ok">
          {notice}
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

      {/* 4. Sync Summary & Conflict Review Card */}
      {summary && (
        <section aria-label={t("vault.syncSummaryConflictReview")} className="space-y-4 ui-card p-4">
          <div className="flex items-start justify-between gap-3">
            <div>
              <div className="flex items-center gap-2">
                <ClipboardCheck size={14} className="shrink-0 text-weak" aria-hidden="true" />
                <h3 className="text-xs font-semibold text-neutral-100">
                  {t("vault.syncSummaryConflictReview")}
                </h3>
              </div>
              {summary.message && <p className="mt-0.5 text-xs text-neutral-200">{summary.message}</p>}
            </div>
            <button
              type="button"
              aria-label={t("vault.dismissSyncSummary")}
              onClick={() => setSummary(null)}
              className="rounded-md p-1 text-weak transition-colors hover:bg-raised hover:text-neutral-100"
            >
              <X size={13} aria-hidden="true" />
            </button>
          </div>

          <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-4 lg:grid-cols-7">
            {summaryStats.map((stat) => (
              <div key={stat.label} className="rounded-md border border-edge bg-bg/60 px-3 py-2">
                <span className="block truncate text-[10px] text-weak">{stat.label}</span>
                <span className="mt-1 block font-mono text-sm font-semibold text-neutral-100 tabular-nums">
                  {stat.value}
                </span>
              </div>
            ))}
          </div>

          <div className="space-y-3 border-t border-edge pt-3.5">
            <div className="flex items-center justify-between gap-2">
              <span className="font-medium text-neutral-200">{t("vault.conflictReview")}</span>
              {summary.conflicts.length === 0 ? (
                <span className="inline-flex items-center gap-1 rounded-md border border-ok/30 bg-ok/12 px-2 py-0.5 text-[10px] font-medium text-ok">
                  <Check size={10} aria-hidden="true" />
                  {t("vault.noConflicts")}
                </span>
              ) : (
                <span className="inline-flex items-center gap-1 rounded-md border border-warn/30 bg-warn/12 px-2 py-0.5 font-mono text-[10px] font-medium text-warn">
                  <AlertTriangle size={10} aria-hidden="true" />
                  {t("vault.conflicts", { count: summary.conflicts.length })}
                </span>
              )}
            </div>

            {summary.conflicts.length > 0 && (
              <ul className="divide-y divide-edge">
                {summary.conflicts.map((conflict, idx) => (
                  <li
                    key={`${conflict.kind}-${conflict.name}-${idx}`}
                    className="space-y-2 py-3 first:pt-1 last:pb-0"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex items-center gap-2">
                        <span className="rounded border border-edge bg-raised px-1.5 py-0.5 font-mono text-[10px] uppercase text-neutral-300">
                          {conflict.kind}
                        </span>
                        <span className="font-mono font-medium text-neutral-100">{conflict.name}</span>
                      </div>
                      <span className="rounded-md border border-warn/30 bg-warn/12 px-2 py-0.5 text-[10px] font-medium text-warn">
                        {conflict.resolution}
                      </span>
                    </div>
                    <div className="grid gap-2 text-[11px] sm:grid-cols-2">
                      <p className="rounded-md border border-edge bg-bg px-3 py-2 text-weak">
                        <span className="font-medium text-neutral-300">{t("vault.local")}</span>
                        <span className="font-mono break-all">{conflict.localSummary}</span>
                      </p>
                      <p className="rounded-md border border-edge bg-bg px-3 py-2 text-weak">
                        <span className="font-medium text-neutral-300">{t("vault.remote")}</span>
                        <span className="font-mono break-all">{conflict.remoteSummary}</span>
                      </p>
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </section>
      )}
    </div>
  );
}
