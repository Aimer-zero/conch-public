import { Bot, X } from "lucide-react";
import { askAi } from "../../lib/agent/askAi";
import { useI18n } from "../../lib/i18n";
import type { RemoteDirectory } from "../../lib/types";
import { sftpBtn, sftpPrimaryMini } from "./sftpShared";

export interface SftpGrepHit {
  path: string;
  line: number;
  text: string;
}

export interface SftpTailPreview {
  name: string;
  fullPath: string;
  content: string;
}

export interface SftpGrepDrawerProps {
  sid: string;
  disabled: boolean;
  directory: RemoteDirectory | null;
  grepOpen: boolean;
  grepQuery: string;
  grepHits: SftpGrepHit[] | null;
  tailPreview: SftpTailPreview | null;
  onGrepQueryChange: (query: string) => void;
  onSubmitGrep: () => void;
  onCloseGrep: () => void;
  onOpenHit: (path: string) => void;
  onCloseTail: () => void;
}

export function SftpGrepDrawer({
  sid,
  disabled,
  directory,
  grepOpen,
  grepQuery,
  grepHits,
  tailPreview,
  onGrepQueryChange,
  onSubmitGrep,
  onCloseGrep,
  onOpenHit,
  onCloseTail,
}: SftpGrepDrawerProps) {
  const { t } = useI18n();

  return (
    <>
      {grepOpen && directory && (
        <section
          aria-label={t("sftp.remoteContentSearch")}
          className="space-y-2 border-b border-white/[0.08] bg-white/[0.025] p-3"
        >
          <form
            className="flex flex-wrap items-center gap-1.5"
            onSubmit={(e) => {
              e.preventDefault();
              onSubmitGrep();
            }}
          >
            <input
              autoFocus
              aria-label={t("sftp.searchTextInDirectory")}
              value={grepQuery}
              disabled={disabled}
              onChange={(e) => onGrepQueryChange(e.target.value)}
              placeholder={t("sftp.grepIn", { path: directory.path })}
              className="conch-input-glass h-7 min-w-44 flex-1 rounded-md px-2.5 font-mono text-[11px] text-neutral-100"
            />
            <button type="submit" className={sftpPrimaryMini} disabled={disabled || !grepQuery.trim()}>
              {t("common.search")}
            </button>
            <button
              type="button"
              className={`${sftpBtn} w-7 px-0`}
              aria-label={t("sftp.closeContentSearch")}
              onClick={onCloseGrep}
            >
              <X size={12} aria-hidden="true" />
            </button>
          </form>
          {grepHits !== null && (
            <div className="max-h-44 overflow-auto rounded-xl border border-white/[0.08] bg-black/35 font-mono text-[11px]">
              {grepHits.length === 0 ? (
                <p className="p-2.5 text-weak">{t("sftp.noMatchingContentFound")}</p>
              ) : (
                <ul className="divide-y divide-white/[0.06]">
                  {grepHits.map((hit, idx) => (
                    <li key={`${hit.path}:${hit.line}:${idx}`}>
                      <button
                        type="button"
                        disabled={disabled}
                        onClick={() => onOpenHit(hit.path)}
                        className="block w-full px-2.5 py-1.5 text-left transition-colors hover:bg-white/[0.06]"
                      >
                        <span className="text-neutral-100">
                          {hit.path}:{hit.line}
                        </span>
                        <span className="ml-2 text-weak">{hit.text}</span>
                      </button>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          )}
        </section>
      )}
      {tailPreview && (
        <section
          aria-label={t("sftp.remoteFileTailPreview")}
          className="space-y-2 border-b border-white/[0.08] bg-white/[0.025] p-3"
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span
              className="truncate font-mono text-[11px] font-medium text-neutral-100"
              title={tailPreview.fullPath}
            >
              tail -n 200 · {tailPreview.name}
            </span>
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                className={sftpPrimaryMini}
                onClick={() =>
                  askAi({
                    prompt: t("sftp.analyzeTheLast200Lines", { fullPath: tailPreview.fullPath }),
                    selection: tailPreview.content.slice(0, 7500),
                    sessionId: sid,
                  })
                }
              >
                <Bot size={12} aria-hidden="true" />
                {t("agent.askAi")}
              </button>
              <button
                type="button"
                className={`${sftpBtn} w-7 px-0`}
                aria-label={t("sftp.closeTailPreview")}
                onClick={onCloseTail}
              >
                <X size={12} aria-hidden="true" />
              </button>
            </div>
          </div>
          <pre className="max-h-48 overflow-auto whitespace-pre-wrap break-all rounded-xl border border-white/[0.08] bg-black/40 p-2.5 font-mono text-[11px] text-neutral-200 select-text">
            {tailPreview.content}
          </pre>
        </section>
      )}
    </>
  );
}
