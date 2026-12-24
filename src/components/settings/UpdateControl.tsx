import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { AlertTriangle, ArrowUpCircle, ExternalLink, FileText, RefreshCw, ShieldCheck } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { flushEditorDrafts } from "../../lib/editorDrafts";
import { flushWorkspace, useSessionStore } from "../../stores/sessions";
import { flushAgentPersistence } from "../../stores/agent";
import { refreshUpdateStatus, useUpdateStore, type UpdateInfo } from "../../stores/updates";
import { useI18nStore, tr } from "../../lib/i18n";
import { workspaceSnapshot } from "../../lib/workspace";
import type { UpdateChannel } from "../../lib/types";
import { Select } from "../Select";
import { ConfirmDialog } from "../ConfirmDialog";

const STAGES_ZH: Record<string, string> = {
  cancelled: "已取消下载，未安装",
  checking: "正在检查更新",
  downloading: "正在下载",
  verifying: "正在校验签名",
  ready: "安装包已下载并通过验证",
  blocked: "安装包已保留，请先处理以下事项",
  installing: "正在备份并安装，请勿退出",
  restarting: "正在重启",
  current: "当前已是最新版本",
  failed: "更新未完成，当前版本保留",
};

const STAGES_EN: Record<string, string> = {
  cancelled: "Download cancelled; not installed",
  checking: "Checking for updates",
  downloading: "Downloading",
  verifying: "Verifying signature",
  ready: "Update package downloaded and verified",
  blocked: "Update package saved; resolve blockers below first",
  installing: "Backing up and installing; please do not quit",
  restarting: "Restarting",
  current: "You are on the latest version",
  failed: "Update did not complete; current version kept",
};

const working = new Set(["checking", "downloading", "verifying", "installing", "restarting"]);

const primaryBtnCls = "ui-btn ui-btn-primary";
const secondaryBtnCls = "ui-btn ui-btn-secondary";

export function UpdateNotice({ onOpen }: { onOpen: () => void }) {
  const info = useUpdateStore((s) => s.info);
  const en = useI18nStore((s) => s.locale) === "en";
  useEffect(() => {
    let stopped = false;
    const event = listen<UpdateInfo>("update-state", (e) => useUpdateStore.getState().receive(e.payload));
    const check = () => {
      void ipc
        .updateCheck(true)
        .then((next) => {
          if (!stopped && next) useUpdateStore.getState().receive(next);
        })
        .catch(() => {});
    };
    void refreshUpdateStatus()
      .then(() => {
        if (!stopped) check();
      })
      .catch(() => {});
    const timer = window.setInterval(check, 60 * 60 * 1000);
    return () => {
      stopped = true;
      clearInterval(timer);
      void event.then((un) => un()).catch(() => {});
    };
  }, []);
  return info?.version ? (
    <button className="text-accent" onClick={onOpen}>
      {tr(en, "settings.update2", { version: info.version })}
    </button>
  ) : null;
}

export function UpdateControl({
  onBusy,
  onReveal,
}: {
  onBusy?: (busy: boolean) => void;
  onReveal?: (blocker: UpdateInfo["blockers"][number]) => void;
}) {
  const info = useUpdateStore((s) => s.info);
  const receive = useUpdateStore((s) => s.receive);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const [cancelling, setCancelling] = useState(false);
  const [channel, setChannel] = useState<UpdateChannel>("stable");
  const [confirmSafeClose, setConfirmSafeClose] = useState(false);
  const primary = useRef<HTMLButtonElement>(null);
  const cancelled = useRef(false);
  const busy = pending || working.has(info?.phase ?? "");
  const downloaded = info?.phase === "ready" || info?.phase === "blocked";
  const isWorking = working.has(info?.phase ?? "");

  useEffect(() => {
    void refreshUpdateStatus().catch((e) => setError(String(e)));
    const event = listen<UpdateInfo>("update-state", (e) => receive(e.payload));
    return () => {
      void event.then((un) => un()).catch(() => {});
    };
  }, [receive]);

  useEffect(() => {
    let alive = true;
    void Promise.resolve(ipc.updateChannelGet?.())
      .then((ch) => {
        if (alive && (ch === "stable" || ch === "beta")) setChannel(ch);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  useEffect(() => {
    if (!isWorking) return;
    const timer = window.setInterval(() => {
      if (!document.hidden) void refreshUpdateStatus().catch(() => {});
    }, 2000);
    return () => clearInterval(timer);
  }, [isWorking]);

  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  useEffect(() => {
    onBusy?.(pending || isWorking || info?.phase === "installing" || info?.phase === "restarting");
    return () => onBusy?.(false);
  }, [pending, isWorking, info?.phase, onBusy]);

  useEffect(() => {
    if (cancelled.current && !busy) {
      cancelled.current = false;
      setCancelling(false);
      primary.current?.focus();
    }
  }, [busy]);

  async function perform(action: () => Promise<void>) {
    if (busy) return;
    setPending(true);
    setError("");
    try {
      await action();
    } catch (e) {
      if (mounted.current) setError(String(e));
    } finally {
      if (mounted.current) setPending(false);
    }
  }

  async function update() {
    if (!info?.version) return;
    const version = info.version;
    const next = downloaded ? await refreshUpdateStatus() : await ipc.updateDownload(version);
    receive(next);
    if (!mounted.current) return;
    if (next.blockers.length || !["ready", "blocked"].includes(next.phase)) return;
    await flushEditorDrafts();
    await flushAgentPersistence();
    await flushWorkspace();
    if (!mounted.current) return;
    receive(await ipc.updateInstall(version));
  }

  async function saveWorkspaceAndCloseSessions() {
    const storeState = useSessionStore?.getState?.();
    const snapshot = storeState
      ? workspaceSnapshot(storeState.tabs, storeState.activeId, storeState.layouts)
      : null;
    await flushEditorDrafts();
    await flushAgentPersistence();
    if (snapshot && snapshot.tabs.length > 0) {
      await ipc.settingsSet("workspace.v1", JSON.stringify(snapshot));
    } else {
      await flushWorkspace().catch(() => {});
    }

    const sessionBlockers = (info?.blockers ?? []).filter((b) => b.kind === "session");
    const blockerSids = new Set(
      sessionBlockers.map((b) => b.sid).filter((sid): sid is string => Boolean(sid)),
    );
    const closedSids = new Set<string>();

    if (storeState) {
      const activeTabs = storeState.tabs.filter(
        (t) => ["open", "connecting", "reconnecting"].includes(t.status) || blockerSids.has(t.sessionId),
      );
      for (const tab of activeTabs) {
        await storeState.disconnectTab(tab.id);
        closedSids.add(tab.sessionId);
      }
    }

    for (const sid of blockerSids) {
      if (!closedSids.has(sid)) {
        await ipc.sessionClose?.(sid);
      }
    }

    const refreshed = await refreshUpdateStatus();
    if (mounted.current && refreshed && refreshed.blockers.length === 0) {
      requestAnimationFrame(() => primary.current?.focus());
    }
  }

  const t = useI18nStore((s) => s.t);
  const en = useI18nStore((s) => s.locale) === "en";
  const stageText = info?.phase ? (en ? STAGES_EN[info.phase] : STAGES_ZH[info.phase]) : undefined;
  const sessionBlockers = (info?.blockers ?? []).filter((b) => b.kind === "session");

  const statusBadge = info?.version
    ? {
        cls: "border-ok/30 bg-ok/12 text-ok",
        label: tr(en, "settings.updateAvailable"),
      }
    : info?.phase === "current"
      ? {
          cls: "border-edge bg-raised text-neutral-300",
          label: tr(en, "settings.upToDate"),
        }
      : null;

  return (
    <section aria-label={t("settings.update")} className="space-y-4 text-xs">
      <div className="divide-y divide-edge overflow-hidden ui-card">
        {/* Row 1: Version & Check Now */}
        <div className="flex flex-wrap items-center justify-between gap-4 px-4 py-3.5">
          <div>
            <div className="flex flex-wrap items-center gap-2">
              <RefreshCw
                size={14}
                className={`shrink-0 text-weak ${isWorking ? "animate-spin" : ""}`}
                aria-hidden="true"
              />
              <p className="text-xs text-neutral-200">
                {t("update.currentVersion")}{" "}
                <strong className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-xs text-neutral-100">
                  {info?.currentVersion ?? tr(en, "settings.loading")}
                </strong>
              </p>
              {statusBadge && (
                <span className={`rounded-md border px-2 py-0.5 text-[10px] font-medium ${statusBadge.cls}`}>
                  {statusBadge.label}
                </span>
              )}
            </div>
            {info?.source && (
              <p className="mt-1.5 flex items-center gap-1.5 text-[11px] text-weak">
                <ShieldCheck size={12} className="shrink-0 text-ok" aria-hidden="true" />
                <span>
                  {tr(en, "settings.sourceSignatureVerifiedBeforeInstall", { source: info.source })}
                </span>
              </p>
            )}
          </div>

          <button
            type="button"
            className={secondaryBtnCls}
            disabled={busy}
            onClick={() => void perform(async () => receive(await ipc.updateCheck()))}
          >
            <RefreshCw size={12} className={busy ? "animate-spin" : ""} aria-hidden="true" />
            {t("update.checkNow")}
          </button>
        </div>

        {/* Row 2: Update Channel Selector */}
        <div className="grid gap-3 px-4 py-3 sm:grid-cols-2 sm:items-center">
          <span className="block text-xs font-medium text-neutral-100">
            {tr(en, "settings.updateChannel")}
          </span>
          <div className="sm:w-52 sm:justify-self-end">
            <Select
              aria-label={tr(en, "settings.updateChannel")}
              className="w-full"
              value={channel}
              disabled={busy}
              onValueChange={(next) => {
                const target: UpdateChannel = next === "beta" ? "beta" : "stable";
                void perform(async () => {
                  const saved = await ipc.updateChannelSet?.(target);
                  if (mounted.current) setChannel(saved === "beta" ? "beta" : target);
                  await refreshUpdateStatus();
                });
              }}
              options={[
                { value: "stable", label: tr(en, "settings.stable") },
                { value: "beta", label: tr(en, "settings.beta") },
              ]}
            />
          </div>
        </div>

        {/* Row 3: Auto-Check Switch */}
        <label className="flex cursor-pointer items-center justify-between gap-4 px-4 py-3 transition-colors hover:bg-raised/35">
          <div className="min-w-0">
            <span className="block text-xs font-medium text-neutral-100">{t("update.autoCheck")}</span>
          </div>
          <input
            type="checkbox"
            aria-label={t("update.autoCheck")}
            className="conch-switch conch-switch-ok shrink-0"
            checked={info?.autoCheck ?? true}
            disabled={!info || busy}
            onChange={(e) => {
              const enabled = e.target.checked;
              void perform(async () => {
                await ipc.settingsSet("update.auto", String(enabled));
                await refreshUpdateStatus();
              });
            }}
          />
        </label>

        {/* Row 4+: Contextual Status / Release Notes / Progress / Errors */}
        {info && !info.configured && (
          <div className="px-4 py-3">
            <p className="text-xs text-weak">{t("update.notConfigured")}</p>
          </div>
        )}

        {info?.configured && !info.installSupported && (
          <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
            <p className="text-xs text-weak">{info.installReason}</p>
            <button
              type="button"
              className={secondaryBtnCls}
              onClick={() =>
                void openUrl("https://github.com/Aimer-zero/conch-public/releases").catch((e) =>
                  setError(String(e)),
                )
              }
            >
              <ExternalLink size={12} aria-hidden="true" />
              {tr(en, "settings.viewReleasePackages")}
            </button>
          </div>
        )}

        {info?.version && info.installSupported && (
          <div className="space-y-3.5 px-4 py-3.5">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="flex items-center gap-2">
                <ArrowUpCircle size={14} className="shrink-0 text-ok" aria-hidden="true" />
                <p className="text-xs font-medium text-neutral-200">
                  {tr(en, "settings.newVersion")}
                  <strong className="font-mono text-neutral-50">{info.version}</strong>
                </p>
              </div>
              <button
                ref={primary}
                type="button"
                className={primaryBtnCls}
                disabled={busy || (downloaded && !!info.blockers.length)}
                onClick={() => void perform(update)}
              >
                {downloaded
                  ? tr(en, "settings.confirmRestartUpdateTo", { version: info.version })
                  : tr(en, "settings.updateToRestart", { version: info.version })}
              </button>
            </div>

            {info.notes && (
              <div className="overflow-hidden rounded-md border border-edge bg-bg">
                <div className="flex items-center gap-1.5 border-b border-edge px-3 py-2 text-[11px] font-medium text-neutral-300">
                  <FileText size={11} className="text-weak" aria-hidden="true" />
                  <span>{tr(en, "settings.releaseNotes")}</span>
                </div>
                <div
                  role="region"
                  tabIndex={0}
                  className="max-h-48 overflow-auto whitespace-pre-wrap p-3 text-xs leading-5 text-neutral-300 select-text"
                  aria-label={tr(en, "settings.releaseNotes")}
                >
                  {info.notes}
                </div>
              </div>
            )}

            <p className="text-[11px] leading-5 text-weak">
              {tr(en, "settings.downloadsAndVerifiesFirstWaits")}
            </p>

            {/* Elevated Blockers Alert */}
            {downloaded && info.blockers.length > 0 && (
              <div
                role="status"
                className="space-y-3 rounded-lg border border-warn/30 bg-warn/10 p-3.5 text-xs"
              >
                <div className="flex items-center gap-2 font-medium text-warn">
                  <AlertTriangle size={14} className="shrink-0" aria-hidden="true" />
                  <p>{tr(en, "settings.pleaseResolveTheFollowingBefore")}</p>
                </div>
                <ul className="divide-y divide-warn/15 rounded-md border border-warn/20 bg-bg/80">
                  {info.blockers.map((b, i) => (
                    <li
                      key={`${b.kind}-${b.sid}-${i}`}
                      className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-neutral-200"
                    >
                      <span>{b.label}</span>
                      {onReveal && (
                        <button
                          type="button"
                          className="rounded-md border border-edge bg-raised px-2.5 py-1 text-[11px] font-medium text-neutral-100 transition-colors hover:border-white/[0.2]"
                          onClick={() => onReveal(b)}
                          aria-label={tr(en, "settings.inspect", { label: b.label })}
                        >
                          {tr(en, "settings.resolve")}
                        </button>
                      )}
                    </li>
                  ))}
                </ul>
                {sessionBlockers.length > 0 && (
                  <div className="pt-0.5">
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => setConfirmSafeClose(true)}
                      className="inline-flex items-center justify-center rounded-md border border-warn/40 bg-bg px-3 py-1.5 text-xs font-medium text-neutral-100 transition-colors hover:bg-raised disabled:opacity-40"
                    >
                      {tr(en, "settings.saveWorkspaceCloseSessionsTo")}
                    </button>
                  </div>
                )}
              </div>
            )}
          </div>
        )}

        {stageText && (
          <div className="px-4 py-3">
            <p role="status" className="text-xs text-neutral-200">
              {stageText}
            </p>
          </div>
        )}

        {info?.phase === "downloading" && (
          <div className="space-y-2.5 px-4 py-3.5">
            <div className="flex items-center justify-between gap-2 text-[11px]">
              <span className="text-neutral-300">{tr(en, "settings.downloadProgress")}</span>
              <p className="font-mono text-weak tabular-nums">
                {(info.downloaded / 1048576).toFixed(1)} MiB
                {info.total ? ` / ${(info.total / 1048576).toFixed(1)} MiB` : ""}
              </p>
            </div>
            <progress
              className="h-2 w-full overflow-hidden rounded-full accent-accent [&::-webkit-progress-bar]:rounded-full [&::-webkit-progress-bar]:bg-raised [&::-webkit-progress-value]:rounded-full [&::-webkit-progress-value]:bg-neutral-200"
              aria-label={tr(en, "settings.updateDownloadProgress")}
              value={info.total ? info.downloaded : undefined}
              max={info.total ?? undefined}
            />
            <div className="flex justify-end">
              <button
                type="button"
                className={secondaryBtnCls}
                disabled={cancelling}
                onClick={() => {
                  cancelled.current = true;
                  setCancelling(true);
                  void ipc.updateCancel().catch((e) => {
                    cancelled.current = false;
                    setCancelling(false);
                    setError(String(e));
                  });
                }}
              >
                {cancelling ? tr(en, "common.cancelling") : tr(en, "settings.cancelDownload")}
              </button>
            </div>
          </div>
        )}

        {(error || info?.error) && (
          <div className="bg-danger/10 px-4 py-3">
            <p role="alert" className="break-words text-xs text-danger select-text">
              {error || info?.error}
            </p>
          </div>
        )}

        {info?.result && (
          <div className="px-4 py-3">
            <p className="text-xs text-weak" role="status">
              {info.result}
            </p>
          </div>
        )}
      </div>

      {confirmSafeClose && (
        <ConfirmDialog
          title={tr(en, "settings.saveWorkspaceCloseActiveSessions")}
          message={tr(en, "settings.conchWillSaveYourCurrent")}
          confirmLabel={tr(en, "settings.saveCloseSessions")}
          cancelLabel={tr(en, "common.cancel")}
          onCancel={() => setConfirmSafeClose(false)}
          onConfirm={() => {
            setConfirmSafeClose(false);
            void perform(saveWorkspaceAndCloseSessions);
          }}
        />
      )}
    </section>
  );
}
