import { SUPPORTED_TERMINAL_ENCODINGS } from "../../lib/shellParityIpc";
import { useI18n } from "../../lib/i18n";
import type { Host, HostBackspaceSequence, HostSessionLogMode } from "../../lib/types";
import { Select } from "../Select";
import { HOST_FIELD_CLS, HOST_LABEL_TITLE_CLS, type HostDraft } from "./hostFormDraft";

interface Props {
  currentHostId?: number;
  savedHosts: Host[];
  draft: HostDraft;
  advError: string | null;
  onPatch: (patch: Partial<HostDraft>) => void;
  onAddJumpHostId: (id: number) => void;
  onRemoveJumpHostIndex: (index: number) => void;
}

export function HostAdvancedSection({
  currentHostId,
  savedHosts,
  draft,
  advError,
  onPatch,
  onAddJumpHostId,
  onRemoveJumpHostIndex,
}: Props) {
  const { t } = useI18n();
  return (
    <div className="divide-y divide-edge rounded-lg border border-edge bg-bg/50 text-xs">
      <div className="p-3">
        <label className="block">
          <span className={HOST_LABEL_TITLE_CLS}>{t("hosts.jumpHostBastion")}</span>
          <Select
            aria-label={t("hosts.jumpHost")}
            className="mt-1 w-full"
            value={draft.jumpHostId?.toString() ?? ""}
            onValueChange={(v) => onPatch({ jumpHostId: v ? Number(v) : null })}
            options={[
              { value: "", label: t("hosts.directConnection") },
              ...savedHosts
                .filter((h) => h.id !== currentHostId)
                .map((h) => ({
                  value: String(h.id),
                  label: `${h.alias} · ${h.username}@${h.host}`,
                })),
            ]}
          />
        </label>
        {savedHosts.length > 0 && (
          <div className="mt-3 space-y-2 border-t border-edge/60 pt-3">
            <div className="flex items-center justify-between gap-2">
              <span className={HOST_LABEL_TITLE_CLS}>{t("shellParity.jumpChainLabel")}</span>
            </div>
            {draft.jumpHostIds.length > 0 && (
              <div className="flex flex-wrap items-center gap-1.5">
                {draft.jumpHostIds.map((jid, idx) => {
                  const jh = savedHosts.find((x) => x.id === jid);
                  return (
                    <span
                      key={`${jid}-${idx}`}
                      className="inline-flex items-center gap-1 rounded border border-edge bg-panel px-2 py-0.5 font-mono text-[11px] text-neutral-200"
                    >
                      <span>
                        {idx + 1}. {jh ? jh.alias : `#${jid}`}
                      </span>
                      <button
                        type="button"
                        aria-label={t("common.delete")}
                        onClick={() => onRemoveJumpHostIndex(idx)}
                        className="text-weak hover:text-danger"
                      >
                        ×
                      </button>
                    </span>
                  );
                })}
              </div>
            )}
            <Select
              aria-label={t("shellParity.jumpChainAdd")}
              className="w-full"
              value=""
              onValueChange={(v) => onAddJumpHostId(Number(v))}
              options={[
                { value: "", label: `+ ${t("shellParity.jumpChainAdd")}` },
                ...savedHosts
                  .filter((h) => h.id !== currentHostId && !draft.jumpHostIds.includes(h.id))
                  .map((h) => ({
                    value: String(h.id),
                    label: `${h.alias} · ${h.username}@${h.host}`,
                  })),
              ]}
            />
          </div>
        )}
      </div>

      <div className="space-y-2.5 p-3">
        <div className="grid grid-cols-2 gap-3">
          <label className="block">
            <span className="text-weak">{t("shellParity.encodingLabel")}</span>
            <Select
              aria-label={t("shellParity.encodingLabel")}
              className="mt-1 w-full"
              value={draft.encoding}
              onValueChange={(encoding) => onPatch({ encoding })}
              options={SUPPORTED_TERMINAL_ENCODINGS.map((enc) => ({ value: enc, label: enc }))}
            />
          </label>
          <label className="block">
            <span className="text-weak">{t("shellParity.backspaceLabel")}</span>
            <Select
              aria-label={t("shellParity.backspaceLabel")}
              className="mt-1 w-full"
              value={draft.backspaceSeq}
              onValueChange={(v) => onPatch({ backspaceSeq: v as HostBackspaceSequence })}
              options={[
                { value: "DEL", label: t("shellParity.backspaceDel") },
                { value: "BS", label: t("shellParity.backspaceBs") },
              ]}
            />
          </label>
        </div>
        <label className="flex cursor-pointer items-center justify-between gap-3 pt-1">
          <span className="text-xs text-neutral-200">{t("shellParity.disableMonitoring")}</span>
          <input
            type="checkbox"
            className="conch-switch conch-switch-warn shrink-0"
            checked={draft.disableMonitoring}
            onChange={(e) => onPatch({ disableMonitoring: e.target.checked })}
          />
        </label>
      </div>

      <div className="space-y-2.5 p-3">
        <label className="block">
          <span className="text-weak">{t("shellParity.sessionLogMode")}</span>
          <Select
            aria-label={t("shellParity.sessionLogMode")}
            className="mt-1 w-full"
            value={draft.sessionLogMode}
            onValueChange={(v) => onPatch({ sessionLogMode: v as HostSessionLogMode })}
            options={[
              { value: "disabled", label: t("shellParity.logDisabled") },
              { value: "printable", label: t("shellParity.logPrintable") },
              { value: "all", label: t("shellParity.logAll") },
            ]}
          />
        </label>
        {draft.sessionLogMode !== "disabled" && (
          <>
            <label className="block">
              <span className="text-weak">{t("shellParity.sessionLogDir")}</span>
              <input
                className={`${HOST_FIELD_CLS} font-mono`}
                value={draft.sessionLogDir}
                placeholder="~/conch-logs"
                onChange={(e) => onPatch({ sessionLogDir: e.target.value })}
              />
            </label>
            <label className="flex cursor-pointer items-center justify-between gap-3">
              <span className="text-xs text-neutral-200">{t("shellParity.sessionLogAutoFilename")}</span>
              <input
                type="checkbox"
                className="conch-switch conch-switch-ok shrink-0"
                checked={draft.sessionLogAutoFilename}
                onChange={(e) => onPatch({ sessionLogAutoFilename: e.target.checked })}
              />
            </label>
          </>
        )}
      </div>

      <div className="space-y-2 p-3">
        <div className="text-[11px] font-medium text-neutral-300">{t("shellParity.hooksTitle")}</div>
        <label className="block">
          <span className="text-weak">{t("shellParity.preConnectHook")}</span>
          <input
            className={`${HOST_FIELD_CLS} font-mono`}
            value={draft.preConnectCmd}
            placeholder="e.g. cloudflared access ..."
            onChange={(e) => onPatch({ preConnectCmd: e.target.value })}
          />
        </label>
        <label className="block">
          <span className="text-weak">{t("shellParity.postConnectHook")}</span>
          <input
            className={`${HOST_FIELD_CLS} font-mono`}
            value={draft.postConnectCmd}
            placeholder="e.g. notify-send connected"
            onChange={(e) => onPatch({ postConnectCmd: e.target.value })}
          />
        </label>
        <label className="block">
          <span className="text-weak">{t("shellParity.preDisconnectHook")}</span>
          <input
            className={`${HOST_FIELD_CLS} font-mono`}
            value={draft.preDisconnectCmd}
            placeholder="e.g. cleanup-vpn"
            onChange={(e) => onPatch({ preDisconnectCmd: e.target.value })}
          />
        </label>
      </div>

      <div className="space-y-2.5 p-3">
        <label className="flex cursor-pointer items-center justify-between gap-3">
          <span className="text-xs text-neutral-200">{t("hosts.enableKeepaliveProbeIdleSockets")}</span>
          <input
            type="checkbox"
            className="conch-switch conch-switch-ok shrink-0"
            checked={draft.kaEnabled}
            onChange={(e) => onPatch({ kaEnabled: e.target.checked })}
          />
        </label>
        {draft.kaEnabled && (
          <div className="grid grid-cols-2 gap-3">
            <label className="block text-xs">
              <span className="text-weak">{t("hosts.intervalSec")}</span>
              <input
                type="number"
                className={`${HOST_FIELD_CLS} font-mono`}
                value={draft.kaInterval}
                onChange={(e) => onPatch({ kaInterval: Number(e.target.value) || 0 })}
              />
            </label>
            <label className="block text-xs">
              <span className="text-weak">{t("hosts.maxMissedProbes")}</span>
              <input
                type="number"
                className={`${HOST_FIELD_CLS} font-mono`}
                value={draft.kaMax}
                onChange={(e) => onPatch({ kaMax: Number(e.target.value) || 0 })}
              />
            </label>
          </div>
        )}
      </div>

      <div className="space-y-2 p-3">
        <div className="grid grid-cols-2 gap-3">
          <label className="block text-xs">
            <span className="text-weak">{t("hosts.connectTimeoutSec")}</span>
            <input
              type="number"
              className={`${HOST_FIELD_CLS} font-mono`}
              value={draft.connTimeout}
              onChange={(e) => onPatch({ connTimeout: Number(e.target.value) || 0 })}
            />
          </label>
          <label className="block text-xs">
            <span className="text-weak">{t("hosts.authTimeoutSec")}</span>
            <input
              type="number"
              className={`${HOST_FIELD_CLS} font-mono`}
              value={draft.authTimeout}
              onChange={(e) => onPatch({ authTimeout: Number(e.target.value) || 0 })}
            />
          </label>
        </div>
        {advError && <p className="text-xs text-danger">{advError}</p>}
      </div>
    </div>
  );
}
