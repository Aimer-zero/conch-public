import type { Dispatch, SetStateAction } from "react";
import { AlertTriangle, Network } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import type { ExpectRule } from "../../lib/ultimateParityIpc";
import type { HostFileTransferMode, HostForwardX11Mode, HostMoshMode, HostProxyType } from "../../lib/types";
import { Select } from "../Select";
import { HostExpectRulesSection } from "./HostExpectRulesSection";
import { HOST_FIELD_CLS, type HostDraft } from "./hostFormDraft";

interface Props {
  draft: HostDraft;
  canKeepProxyPassword: boolean;
  netSecError: string | null;
  onPatch: (patch: Partial<HostDraft>) => void;
  setExpectRules: Dispatch<SetStateAction<ExpectRule[]>>;
}

export function HostNetworkSecuritySection({
  draft,
  canKeepProxyPassword,
  netSecError,
  onPatch,
  setExpectRules,
}: Props) {
  const { t } = useI18n();
  return (
    <div
      aria-label={t("hosts.networkSecurity")}
      className="divide-y divide-edge rounded-lg border border-edge bg-bg/50 text-xs"
    >
      <div className="space-y-2 p-3">
        <label
          title={t("hosts.securityNoticeEnableOnlyOn")}
          className="flex cursor-pointer items-center justify-between gap-3 text-neutral-100"
        >
          <span>{t("hosts.enableForwardagentSshAgentForwarding")}</span>
          <input
            type="checkbox"
            className="conch-switch conch-switch-warn shrink-0"
            checked={draft.forwardAgent}
            onChange={(e) => onPatch({ forwardAgent: e.target.checked })}
          />
        </label>
        {draft.forwardAgent && (
          <p className="flex items-start gap-1.5 rounded-md border border-warn/25 bg-warn/[0.08] px-2.5 py-1.5 text-[11px] leading-4 text-warn">
            <AlertTriangle size={12} className="mt-0.5 shrink-0" aria-hidden="true" />
            <span>{t("hosts.securityNoticeEnableOnlyOn")}</span>
          </p>
        )}
      </div>

      <div className="p-3">
        <label className="flex cursor-pointer items-center justify-between gap-3 text-neutral-100">
          <span>{t("hosts.autoRecordTerminalSessionCast")}</span>
          <input
            type="checkbox"
            className="conch-switch conch-switch-ok shrink-0"
            checked={draft.autoRecord}
            onChange={(e) => onPatch({ autoRecord: e.target.checked })}
          />
        </label>
      </div>

      <div className="space-y-2 p-3">
        <label
          title={t("hosts.legacyCryptoHint")}
          className="flex cursor-pointer items-center justify-between gap-3 text-neutral-100"
        >
          <span>{t("hosts.legacyCryptoToggle")}</span>
          <input
            type="checkbox"
            className="conch-switch conch-switch-warn shrink-0"
            checked={draft.legacyCrypto}
            onChange={(e) => onPatch({ legacyCrypto: e.target.checked })}
          />
        </label>
        {draft.legacyCrypto && (
          <p className="flex items-start gap-1.5 rounded-md border border-warn/25 bg-warn/[0.08] px-2.5 py-1.5 text-[11px] leading-4 text-warn">
            <AlertTriangle size={12} className="mt-0.5 shrink-0" aria-hidden="true" />
            <span>{t("hosts.legacyCryptoHint")}</span>
          </p>
        )}
      </div>

      <div className="p-3">
        <label
          title={t("hosts.bastionSinglePtyHint")}
          className="flex cursor-pointer items-center justify-between gap-3 text-neutral-100"
        >
          <span>{t("hosts.bastionSinglePtyToggle")}</span>
          <input
            type="checkbox"
            className="conch-switch conch-switch-ok shrink-0"
            checked={draft.bastionSinglePty}
            onChange={(e) => onPatch({ bastionSinglePty: e.target.checked })}
          />
        </label>
      </div>

      {/* Bastion / Expect Auto-Login Script Rules */}
      <HostExpectRulesSection rules={draft.expectRules} setRules={setExpectRules} />

      <div className="p-3" title={t("hosts.moshModeHint")}>
        <label className="block">
          <span className="text-neutral-200">{t("hosts.moshMode")}</span>
          <Select
            aria-label={t("hosts.moshMode")}
            className="mt-1 w-full"
            value={draft.moshMode}
            onValueChange={(v) => onPatch({ moshMode: v as HostMoshMode })}
            options={[
              { value: "off", label: t("hosts.moshModeOff") },
              { value: "auto", label: t("hosts.moshModeAuto") },
              { value: "force", label: t("hosts.moshModeForce") },
            ]}
          />
        </label>
      </div>

      <div className="p-3" title={t("hosts.forwardX11Hint")}>
        <label className="block">
          <span className="text-neutral-200">{t("hosts.forwardX11")}</span>
          <Select
            aria-label={t("hosts.forwardX11")}
            className="mt-1 w-full"
            value={draft.forwardX11}
            onValueChange={(v) => onPatch({ forwardX11: v as HostForwardX11Mode })}
            options={[
              { value: "off", label: t("hosts.forwardX11Off") },
              { value: "untrusted", label: t("hosts.forwardX11Untrusted") },
              { value: "trusted", label: t("hosts.forwardX11Trusted") },
            ]}
          />
        </label>
      </div>

      <div className="p-3" title={t("hosts.fileTransferHint")}>
        <label className="block">
          <span className="text-neutral-200">{t("hosts.fileTransferMode")}</span>
          <Select
            aria-label={t("hosts.fileTransferMode")}
            className="mt-1 w-full"
            value={draft.fileTransferMode}
            onValueChange={(v) => onPatch({ fileTransferMode: v as HostFileTransferMode })}
            options={[
              { value: "auto", label: t("hosts.fileTransferAuto") },
              { value: "sftp", label: t("hosts.fileTransferSftp") },
              { value: "scp", label: t("hosts.fileTransferScp") },
            ]}
          />
        </label>
      </div>

      <div className="space-y-2.5 p-3">
        <label className="block">
          <span className="inline-flex items-center gap-1.5 text-neutral-200">
            <Network size={12} className="text-weak" aria-hidden="true" />
            <span>{t("hosts.proxyType")}</span>
          </span>
          <Select
            aria-label={t("hosts.proxyType")}
            className="mt-1 w-full"
            value={draft.proxyType}
            onValueChange={(v) => onPatch({ proxyType: v as HostProxyType })}
            options={[
              { value: "", label: t("hosts.direct") },
              { value: "http", label: t("hosts.httpProxy") },
              { value: "socks5", label: t("hosts.socks5Proxy") },
              { value: "command", label: "ProxyCommand" },
            ]}
          />
        </label>

        {(draft.proxyType === "http" || draft.proxyType === "socks5") && (
          <div className="space-y-2.5">
            <div className="flex gap-3">
              <label className="min-w-0 flex-1">
                <span className="text-weak">{t("hosts.proxyHost")}</span>
                <input
                  aria-label={t("hosts.proxyHost")}
                  className={`${HOST_FIELD_CLS} font-mono`}
                  value={draft.proxyHost}
                  placeholder="127.0.0.1"
                  onChange={(e) => onPatch({ proxyHost: e.target.value })}
                />
              </label>
              <label className="w-28 shrink-0">
                <span className="text-weak">{t("hosts.proxyPort")}</span>
                <input
                  aria-label={t("hosts.proxyPort")}
                  type="number"
                  min={1}
                  max={65535}
                  className={`${HOST_FIELD_CLS} font-mono`}
                  value={draft.proxyPort}
                  onChange={(e) => onPatch({ proxyPort: Number(e.target.value) || 0 })}
                />
              </label>
            </div>
            <div className="grid grid-cols-2 gap-3" title={t("hosts.proxyCredentialsHint")}>
              <label className="min-w-0">
                <span className="text-weak">{t("hosts.proxyUsername")}</span>
                <input
                  aria-label={t("hosts.proxyUsername")}
                  className={HOST_FIELD_CLS}
                  value={draft.proxyUsername}
                  autoComplete="off"
                  spellCheck={false}
                  onChange={(e) => onPatch({ proxyUsername: e.target.value })}
                />
              </label>
              <label className="min-w-0">
                <span className="text-weak">{t("hosts.proxyPassword")}</span>
                <input
                  aria-label={t("hosts.proxyPassword")}
                  className={HOST_FIELD_CLS}
                  type="password"
                  value={draft.proxyPassword}
                  autoComplete="new-password"
                  placeholder={canKeepProxyPassword ? t("hosts.proxyPasswordKeep") : ""}
                  onChange={(e) => onPatch({ proxyPassword: e.target.value })}
                />
              </label>
            </div>
          </div>
        )}

        {draft.proxyType === "command" && (
          <div className="space-y-2">
            <label className="block">
              <span className="text-weak">ProxyCommand</span>
              <input
                aria-label="ProxyCommand"
                className={`${HOST_FIELD_CLS} font-mono`}
                value={draft.proxyCommand}
                placeholder="cloudflared access ssh --hostname %h"
                onChange={(e) => onPatch({ proxyCommand: e.target.value })}
              />
            </label>
            <p className="text-[11px] leading-4 text-weak">
              {t("hosts.supports")}
              <code className="rounded bg-white/[0.06] px-1 font-mono text-neutral-200">%h</code> /{" "}
              <code className="rounded bg-white/[0.06] px-1 font-mono text-neutral-200">%p</code> /{" "}
              <code className="rounded bg-white/[0.06] px-1 font-mono text-neutral-200">%r</code>
              {t("hosts.placeholdersEG")}
              <code className="font-mono text-neutral-300">aws ssm start-session --target %h ...</code>
            </p>
            <p className="flex items-start gap-1.5 rounded-md border border-warn/30 bg-warn/10 px-2.5 py-1.5 text-[11px] leading-4 text-warn">
              <AlertTriangle size={12} className="mt-0.5 shrink-0" aria-hidden="true" />
              <span>{t("hosts.securityWarningProxycommandRunsLocal")}</span>
            </p>
          </div>
        )}

        {netSecError && <p className="text-xs text-danger">{netSecError}</p>}
      </div>
    </div>
  );
}
