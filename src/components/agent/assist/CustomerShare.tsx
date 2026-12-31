import { Activity, Database, Loader2, Server, ShieldCheck, Unplug } from "lucide-react";
import { useState } from "react";
import { errMsg } from "../../../lib/error";
import { useI18n } from "../../../lib/i18n";
import { Select } from "../../Select";
import { formatRemaining } from "./probeCommands";
import { type AccessCheck, type Preview, share, useCustomerShare } from "./share";

const button =
  "inline-flex h-8 shrink-0 items-center justify-center gap-1.5 rounded-md border border-edge bg-panel px-3 font-medium hover:bg-hover disabled:opacity-40";

export function ShareIndicator() {
  const { status, active, stop, error } = useCustomerShare();
  const { t } = useI18n();
  if (!active || !status) return null;
  return (
    <button
      type="button"
      onClick={() => void stop()}
      title={error || status.relay}
      className="statusbar-action gap-2 border-l border-edge pl-2.5 text-warn"
    >
      <Unplug size={12} />
      {t(status.allowProposals ? "share.proposalIndicator" : "share.indicator", {
        count: status.resources.length,
      })}
    </button>
  );
}

export function CustomerShare({ session }: { session: ReturnType<typeof useCustomerShare> }) {
  const { t } = useI18n();
  const [text, setText] = useState("");
  const [preview, setPreview] = useState<Preview | null>(null);
  const [selected, setSelected] = useState<string[]>([]);
  const [verified, setVerified] = useState(false);
  const [allowCommands, setAllowCommands] = useState(false);
  const [allowProposals, setAllowProposals] = useState(false);
  const [minutes, setMinutes] = useState("30");
  const [busy, setBusy] = useState("");
  const [checks, setChecks] = useState<AccessCheck[]>([]);
  const [error, setError] = useState("");
  const { status, active, stop } = session;
  const access = active ? status : preview;
  const hasSsh = preview?.resources.some((r) => r.engine === "ssh" && selected.includes(r.alias));
  const showProposals = active ? status?.allowProposals : allowProposals;
  const message = error || session.error || (!preview && !text && status?.error);
  async function perform(kind: string, work: () => Promise<void>) {
    setBusy(kind);
    setError("");
    try {
      await work();
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setBusy("");
    }
  }
  function resetPermissions() {
    setVerified(false);
    setAllowCommands(false);
    setAllowProposals(false);
  }
  function reset() {
    setPreview(null);
    setText("");
    resetPermissions();
    setSelected([]);
    setChecks([]);
    setError("");
  }
  const checkInvite = () =>
    perform("invite", async () => {
      const next = await share.preview(text.trim());
      reset();
      setPreview(next);
    });
  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-5 py-6">
      <div className="mx-auto w-full max-w-3xl space-y-4">
        <div className="flex items-center justify-between gap-3">
          <div>
            <h2 className="text-[15px] font-semibold">
              {active
                ? t(
                    status?.phase === "connected"
                      ? showProposals
                        ? "share.proposalSharing"
                        : "share.sharing"
                      : "share.connecting",
                  )
                : t("share.title")}
            </h2>
          </div>
          {active && (
            <button type="button" className={button + " text-danger"} onClick={() => void stop()}>
              <Unplug size={14} />
              {t("share.stop")}
            </button>
          )}
        </div>
        {message && (
          <div role="alert" className="break-words text-danger">
            {message}
          </div>
        )}
        {!access ? (
          <div className="space-y-3">
            <label htmlFor="assist-invite" className="block text-neutral-300">
              {t("share.invite")}
            </label>
            <textarea
              id="assist-invite"
              value={text}
              onChange={(e) => setText(e.target.value)}
              spellCheck={false}
              autoComplete="off"
              disabled={!!busy}
              maxLength={8192}
              className="h-24 w-full resize-y rounded-md border border-edge bg-panel px-3 py-2 font-mono text-xs focus:border-neutral-500 focus:outline-none"
              placeholder={t("share.paste")}
            />
            <button
              type="button"
              className={button}
              onClick={() => void checkInvite()}
              disabled={!text.trim() || !!busy}
            >
              {t("share.review")}
            </button>
          </div>
        ) : (
          <>
            <div className="flex flex-wrap items-center justify-between gap-3 rounded-md border border-edge bg-sidebar px-3 py-3">
              <div className="min-w-0">
                <div className="flex items-center gap-2">
                  <ShieldCheck size={14} />
                  <span className="break-all font-mono">{access.fingerprint}</span>
                </div>
                <div className="mt-1 break-all text-weak">{access.relay}</div>
              </div>
              {active ? (
                <span className="font-mono tabular-nums text-ok">
                  {formatRemaining(access.expiresAtMs, Date.now())}
                </span>
              ) : (
                <button
                  type="button"
                  className="text-weak hover:text-neutral-100"
                  disabled={!!busy}
                  onClick={reset}
                >
                  {t("share.replace")}
                </button>
              )}
            </div>
            <div className="flex items-baseline justify-between">
              <h3 className="font-semibold">{t("share.resources")}</h3>
              <span className="text-weak">
                {active
                  ? t("share.count", { count: status?.checks ?? 0 })
                  : t("share.selected", { count: selected.length })}
              </span>
            </div>
            <div className="max-h-[36vh] divide-y divide-edge overflow-y-auto rounded-md border border-edge bg-panel">
              {access.resources.map((r) => {
                const result = checks.find((v) => v.target === r.alias);
                const picked = selected.includes(r.alias);
                return (
                  <label
                    key={r.alias}
                    className="flex min-h-11 flex-wrap items-center gap-2 px-3 py-2 hover:bg-hover"
                  >
                    {!active && (
                      <input
                        type="checkbox"
                        className="accent-neutral-200"
                        checked={picked}
                        disabled={!!busy || (!picked && selected.length >= 16)}
                        onChange={() => {
                          resetPermissions();
                          setSelected((prev) =>
                            picked ? prev.filter((v) => v !== r.alias) : [...prev, r.alias],
                          );
                        }}
                      />
                    )}
                    {r.engine === "ssh" ? (
                      <Server size={14} className="text-weak" />
                    ) : (
                      <Database size={14} className="text-weak" />
                    )}
                    <span className="w-12 text-[11px] uppercase text-weak">{r.engine}</span>
                    <span className="min-w-24 flex-1 truncate" title={r.name}>
                      {r.name || r.alias}
                    </span>
                    {r.env && (
                      <span className={r.env.toLowerCase() === "prod" ? "text-warn" : "text-weak"}>
                        {r.env}
                      </span>
                    )}
                    <span className="font-mono text-weak">{r.alias}</span>
                    {!active && result && picked && (
                      <span className={result.ok ? "text-ok" : "basis-full pl-6 text-danger"}>
                        {result.ok ? result.durationMs + " ms" : result.error}
                      </span>
                    )}
                  </label>
                );
              })}
              {!access.resources.length && <p className="p-4 text-weak">{t("share.empty")}</p>}
            </div>
            {active && (status?.allowCommands || showProposals) && (
              <p className="text-weak">
                {[status?.allowCommands && t("share.commands"), showProposals && t("share.proposals")]
                  .filter(Boolean)
                  .join(" · ")}
              </p>
            )}
            {active
              ? null
              : preview && (
                  <>
                    {preview.excludedSsh > 0 && (
                      <p className="text-weak">{t("share.excluded", { count: preview.excludedSsh })}</p>
                    )}
                    <div className="flex flex-wrap items-center justify-between gap-3">
                      <div className="flex items-center gap-2">
                        <span className="text-weak">{t("share.duration")}</span>
                        <div className="w-28">
                          <Select
                            value={minutes}
                            onValueChange={setMinutes}
                            aria-label={t("share.duration")}
                            options={[15, 30, 60, 120].map((n) => ({
                              value: String(n),
                              label: t("share.minutes", { n }),
                            }))}
                          />
                        </div>
                        <span className="text-weak">
                          {t("share.until", {
                            time: new Date(
                              Math.min(preview.expiresAtMs, Date.now() + Number(minutes) * 60000),
                            ).toLocaleTimeString(),
                          })}
                        </span>
                      </div>
                      <button
                        type="button"
                        className={button}
                        disabled={!!busy || !selected.length}
                        onClick={() =>
                          void perform("check", async () =>
                            setChecks(await share.check(preview.id, selected)),
                          )
                        }
                      >
                        {busy === "check" ? (
                          <Loader2 size={13} className="animate-spin" />
                        ) : (
                          <Activity size={13} />
                        )}
                        {t("share.test")}
                      </button>
                    </div>
                    {hasSsh && (
                      <fieldset disabled={!!busy} className="flex flex-wrap gap-x-6 gap-y-2">
                        <label className="inline-flex items-center gap-2">
                          <input
                            type="checkbox"
                            className="accent-neutral-200"
                            checked={allowCommands}
                            onChange={(e) => {
                              setVerified(false);
                              setAllowCommands(e.target.checked);
                            }}
                          />
                          {t("share.commands")}
                        </label>
                        <label className="inline-flex items-center gap-2">
                          <input
                            type="checkbox"
                            className="accent-neutral-200"
                            checked={allowProposals}
                            disabled={!preview.proposalsEnabled}
                            onChange={(e) => {
                              setVerified(false);
                              setAllowProposals(e.target.checked);
                            }}
                          />
                          {t("share.proposals")}
                        </label>
                        {!preview.proposalsEnabled && (
                          <span className="text-weak">{t("share.proposalsOff")}</span>
                        )}
                      </fieldset>
                    )}
                    {preview.insecure && <p className="text-warn">{t("share.insecure")}</p>}
                    <div className="flex flex-wrap items-center justify-between gap-3 border-t border-edge pt-4">
                      <label className="flex max-w-lg items-center gap-2 leading-5">
                        <input
                          type="checkbox"
                          className="accent-neutral-200"
                          checked={verified}
                          disabled={!!busy}
                          onChange={(e) => setVerified(e.target.checked)}
                        />
                        {t(allowProposals ? "share.confirmProposals" : "share.confirm")}
                      </label>
                      <button
                        type="button"
                        disabled={!!busy || !selected.length || !verified}
                        className="h-8 rounded-md bg-neutral-100 px-4 font-semibold text-neutral-950 disabled:opacity-40"
                        onClick={() =>
                          void perform("start", async () => {
                            await share.start(
                              preview.id,
                              selected,
                              Number(minutes),
                              !!hasSsh && allowCommands,
                              !!hasSsh && allowProposals,
                            );
                            reset();
                          })
                        }
                      >
                        {t("share.start")}
                      </button>
                    </div>
                  </>
                )}
          </>
        )}
      </div>
    </div>
  );
}
