import { useId, useState } from "react";
import { Award, Eye, EyeOff, FolderOpen, KeyRound, Shield } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import type { KeyInspection } from "../../lib/types";
import { formatCertParts, formatKeyFormat, HOST_LABEL_TITLE_CLS, type HostDraft } from "./hostFormDraft";

interface Props {
  isEditing: boolean;
  draft: HostDraft;
  keyInspect: KeyInspection | null;
  certInspect: KeyInspection | null;
  pickingKey: boolean;
  disabled: boolean;
  onPatch: (patch: Partial<HostDraft>) => void;
  onChooseKey: () => void;
  onChooseCert: () => void;
}

export function HostSshAuthSection({
  isEditing,
  draft,
  keyInspect,
  certInspect,
  pickingKey,
  disabled,
  onPatch,
  onChooseKey,
  onChooseCert,
}: Props) {
  const { t, en } = useI18n();
  const passwordId = useId();
  const passphraseId = useId();
  const certId = useId();
  const [showPassword, setShowPassword] = useState(false);
  const [showPassphrase, setShowPassphrase] = useState(false);

  const keyName = draft.keyPath.split(/[/\\]/).pop() || draft.keyPath;
  const activeCert = certInspect?.cert ?? (!draft.certificatePath.trim() ? keyInspect?.cert : null);

  return (
    <div className="border-t border-edge/70 pt-3">
      {draft.authType === "password" && (
        <div>
          <label htmlFor={passwordId} className={HOST_LABEL_TITLE_CLS}>
            {t("common.password")}
            {isEditing && <span className="font-normal text-weak">{t("hosts.leaveBlankToKeep")}</span>}
          </label>
          <div className="relative mt-1">
            <input
              id={passwordId}
              type={showPassword ? "text" : "password"}
              className="conch-input-glass h-8 w-full rounded-md pl-2.5 pr-9 text-[13px] text-neutral-100 placeholder:text-weak/70"
              value={draft.password}
              onChange={(e) => onPatch({ password: e.target.value })}
            />
            <button
              type="button"
              tabIndex={-1}
              aria-label={showPassword ? t("hosts.hidePassword") : t("hosts.showPassword")}
              onClick={() => setShowPassword((v) => !v)}
              className="absolute right-1 top-1/2 flex h-6 w-6 -translate-y-1/2 items-center justify-center rounded text-weak transition-colors hover:bg-white/[0.06] hover:text-neutral-200"
            >
              {showPassword ? <EyeOff size={13} aria-hidden="true" /> : <Eye size={13} aria-hidden="true" />}
            </button>
          </div>
        </div>
      )}

      {draft.authType === "key" && (
        <div className="space-y-3">
          <div>
            <span
              id="key-file-label"
              title={t("hosts.privateKeyFormatsHint")}
              className={HOST_LABEL_TITLE_CLS}
            >
              {t("hosts.privateKeyFile")}
            </span>
            <div
              role="group"
              aria-labelledby="key-file-label"
              className="conch-input-glass mt-1 flex h-8 min-w-0 items-center gap-2 rounded-md pl-2.5 pr-1"
            >
              {draft.keyPath ? (
                <KeyRound size={14} className="shrink-0 text-neutral-300" aria-hidden="true" />
              ) : (
                <FolderOpen size={14} className="shrink-0 text-weak" aria-hidden="true" />
              )}
              <span
                className={`min-w-0 flex-1 truncate text-xs ${
                  draft.keyPath ? "select-text font-mono text-neutral-100" : "text-weak"
                }`}
                title={keyName || undefined}
              >
                {keyName || t("hosts.noPrivateKeySelected")}
              </span>
              <button
                type="button"
                disabled={disabled}
                onClick={onChooseKey}
                aria-label={draft.keyPath ? t("hosts.changePrivateKeyFile") : t("hosts.browsePrivateKeyFile")}
                className="shrink-0 rounded border border-edge bg-raised px-2 py-0.5 text-xs font-medium text-neutral-100 transition-colors hover:border-white/[0.2] hover:bg-white/[0.1] disabled:opacity-50"
              >
                {pickingKey ? t("hosts.selecting") : draft.keyPath ? t("hosts.change") : t("hosts.browse")}
              </button>
            </div>
            {keyInspect && (
              <div
                data-key-inspection
                className="mt-1.5 flex items-center gap-1.5 truncate rounded border border-edge bg-panel px-2 py-1 font-mono text-[11px] text-neutral-300"
              >
                <KeyRound size={11} className="shrink-0 text-neutral-400" aria-hidden="true" />
                <span className="truncate">
                  {[
                    keyInspect.isFido ? t("hosts.keyMetaFido2") : formatKeyFormat(keyInspect.format, t),
                    keyInspect.algorithm,
                    keyInspect.encrypted ? t("hosts.keyMetaEncrypted") : null,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </span>
              </div>
            )}
          </div>
          <div>
            <label htmlFor={certId} title={t("hosts.opensshUserCertHint")} className={HOST_LABEL_TITLE_CLS}>
              {t("hosts.opensshUserCert")}
            </label>
            <div className="mt-1 flex items-center gap-1.5">
              <input
                id={certId}
                className="conch-input-glass h-8 min-w-0 flex-1 rounded-md px-2.5 font-mono text-[12px] text-neutral-100 placeholder:text-weak/70"
                value={draft.certificatePath}
                placeholder={t("hosts.opensshUserCertPlaceholder")}
                autoCapitalize="none"
                spellCheck={false}
                onChange={(e) => onPatch({ certificatePath: e.target.value })}
              />
              <button
                type="button"
                disabled={disabled}
                onClick={onChooseCert}
                aria-label={t("hosts.browseCertFile")}
                className="h-8 shrink-0 rounded-md border border-edge bg-raised px-2.5 text-xs font-medium text-neutral-200 transition-colors hover:border-white/[0.2] hover:bg-white/[0.1] disabled:opacity-50"
              >
                {t("hosts.browse")}
              </button>
            </div>
            {activeCert && (
              <div
                data-cert-inspection
                className={`mt-1.5 flex items-center gap-1.5 truncate rounded border px-2 py-1 font-mono text-[11px] ${
                  activeCert.isExpired
                    ? "border-danger/35 bg-danger/10 text-danger"
                    : "border-ok/30 bg-ok/10 text-ok"
                }`}
              >
                <Award size={11} className="shrink-0" aria-hidden="true" />
                <span className="truncate">{formatCertParts(activeCert, t)}</span>
              </div>
            )}
          </div>
          <div>
            <label htmlFor={passphraseId} className={HOST_LABEL_TITLE_CLS}>
              {en
                ? isEditing
                  ? "Key Passphrase (leave blank to keep)"
                  : "Key Passphrase (optional)"
                : `密钥口令${isEditing ? "（留空则不修改）" : "（如有）"}`}
            </label>
            <div className="relative mt-1">
              <input
                id={passphraseId}
                type={showPassphrase ? "text" : "password"}
                className="conch-input-glass h-8 w-full rounded-md pl-2.5 pr-9 text-[13px] text-neutral-100 placeholder:text-weak/70"
                value={draft.passphrase}
                onChange={(e) => onPatch({ passphrase: e.target.value })}
              />
              <button
                type="button"
                tabIndex={-1}
                aria-label={showPassphrase ? t("hosts.hidePassphrase") : t("hosts.showPassphrase")}
                onClick={() => setShowPassphrase((v) => !v)}
                className="absolute right-1 top-1/2 flex h-6 w-6 -translate-y-1/2 items-center justify-center rounded text-weak transition-colors hover:bg-white/[0.06] hover:text-neutral-200"
              >
                {showPassphrase ? (
                  <EyeOff size={13} aria-hidden="true" />
                ) : (
                  <Eye size={13} aria-hidden="true" />
                )}
              </button>
            </div>
          </div>
        </div>
      )}

      {draft.authType === "agent" && (
        <p className="flex items-center gap-2 rounded-md border border-edge bg-panel px-2.5 py-2 text-[11.5px] text-neutral-300">
          <KeyRound size={13} className="shrink-0 text-neutral-400" aria-hidden="true" />
          <span>{t("hosts.usesTheLocalSshAgent")}</span>
        </p>
      )}

      {draft.authType === "keyboard-interactive" && (
        <p className="flex items-center gap-2 rounded-md border border-edge bg-panel px-2.5 py-2 text-[11.5px] text-neutral-300">
          <Shield size={13} className="shrink-0 text-neutral-400" aria-hidden="true" />
          <span>{t("hosts.promptsInteractivelyForOtpMfa")}</span>
        </p>
      )}
    </div>
  );
}
