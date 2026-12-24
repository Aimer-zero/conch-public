import { tr } from "../../lib/i18n";
import { Bell, Bot, Check } from "lucide-react";
import { Select } from "../Select";
import type { ScheduleNotifyPolicy, WebhookChannel } from "../../lib/ipc";

const QUIET_PRESETS = [
  { labelZh: "夜间 23:00–07:00", labelEn: "Night 23:00–07:00", start: "23:00", end: "07:00" },
  { labelZh: "深夜 00:00–06:00", labelEn: "Late 00:00–06:00", start: "00:00", end: "06:00" },
  { labelZh: "午休 12:00–13:30", labelEn: "Noon 12:00–13:30", start: "12:00", end: "13:30" },
];

const fieldCls =
  "conch-input-glass h-8 w-full rounded-md px-2.5 text-xs text-neutral-100 placeholder:text-weak/75 disabled:opacity-50";

function parseClampedInt(raw: string, fallback: number, min: number, max: number): number {
  const n = Number.parseInt(raw.trim(), 10);
  if (!Number.isFinite(n)) return fallback;
  return Math.max(min, Math.min(max, n));
}

interface Props {
  en: boolean;
  notifyPolicy: ScheduleNotifyPolicy;
  onNotifyPolicyChange: (v: ScheduleNotifyPolicy) => void;
  aiSummary: boolean;
  onAiSummaryChange: (v: boolean) => void;
  consecutiveThresholdDraft: string;
  onConsecutiveChange: (v: string) => void;
  cooldownMinsDraft: string;
  onCooldownChange: (v: string) => void;
  quietHoursStart: string;
  onQuietStartChange: (v: string) => void;
  quietHoursEnd: string;
  onQuietEndChange: (v: string) => void;
  notifyOnRecovery: boolean;
  onNotifyOnRecoveryChange: (v: boolean) => void;
  webhooks: WebhookChannel[];
  webhookIds: string[];
  onToggleWebhook: (id: string) => void;
}

export function ScheduleNotifyTab({
  en,
  notifyPolicy,
  onNotifyPolicyChange,
  aiSummary,
  onAiSummaryChange,
  consecutiveThresholdDraft,
  onConsecutiveChange,
  cooldownMinsDraft,
  onCooldownChange,
  quietHoursStart,
  onQuietStartChange,
  quietHoursEnd,
  onQuietEndChange,
  notifyOnRecovery,
  onNotifyOnRecoveryChange,
  webhooks,
  webhookIds,
  onToggleWebhook,
}: Props) {
  return (
    <div className="space-y-4">
      <div className="grid gap-3 sm:grid-cols-2 sm:items-end">
        <div>
          <label className="mb-1.5 block text-[11px] font-medium text-neutral-300">
            {tr(en, "scheduler.notificationPolicy")}
          </label>
          <Select
            aria-label={tr(en, "scheduler.notificationPolicy")}
            className="w-full"
            value={notifyPolicy}
            onValueChange={(v) => onNotifyPolicyChange(v as ScheduleNotifyPolicy)}
            options={[
              { value: "on_anomaly", label: tr(en, "scheduler.onlyOnAnomalyError") },
              { value: "always", label: tr(en, "scheduler.alwaysNotify") },
              { value: "never", label: tr(en, "scheduler.silentLogOnly") },
            ]}
          />
        </div>
        <label className="flex min-h-[32px] cursor-pointer items-center justify-between gap-2.5 rounded-md border border-edge bg-panel px-3 py-1.5 text-[11px] text-neutral-200 transition-colors hover:border-white/[0.16]">
          <span className="flex items-center gap-1.5">
            <Bot size={12} className="shrink-0 text-neutral-400" aria-hidden="true" />
            <span>{tr(en, "scheduler.generateAiRootCauseBrief")}</span>
          </span>
          <input
            type="checkbox"
            className="conch-switch shrink-0"
            checked={aiSummary}
            onChange={(e) => onAiSummaryChange(e.target.checked)}
          />
        </label>
      </div>

      {/* Alert noise reduction card */}
      <div className="space-y-3 rounded-lg border border-edge bg-panel p-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="inline-flex items-center gap-1.5 text-[11px] font-medium text-neutral-200">
            <Bell size={12} className="text-neutral-400" aria-hidden="true" />
            {tr(en, "scheduler.alertDeduplicationQuietHours")}
          </span>
          <div className="flex flex-wrap items-center gap-1">
            {QUIET_PRESETS.map((qp) => (
              <button
                key={qp.start}
                type="button"
                onClick={() => {
                  onQuietStartChange(qp.start);
                  onQuietEndChange(qp.end);
                }}
                className="rounded-md border border-edge bg-bg px-2 py-0.5 text-[10px] text-weak transition-colors hover:border-white/[0.18] hover:text-neutral-100"
              >
                {en ? qp.labelEn : qp.labelZh}
              </button>
            ))}
            {(quietHoursStart || quietHoursEnd) && (
              <button
                type="button"
                onClick={() => {
                  onQuietStartChange("");
                  onQuietEndChange("");
                }}
                className="rounded-md px-1.5 py-0.5 text-[10px] text-weak hover:text-neutral-200"
              >
                {tr(en, "scheduler.clear")}
              </button>
            )}
          </div>
        </div>

        <div className="grid grid-cols-2 items-end gap-3 sm:grid-cols-4">
          <div>
            <label htmlFor="sched-consecutive-threshold" className="mb-1 block text-[10.5px] text-weak">
              {tr(en, "scheduler.consecutive120")}
            </label>
            <input
              id="sched-consecutive-threshold"
              type="number"
              min={1}
              max={20}
              value={consecutiveThresholdDraft}
              onChange={(e) => onConsecutiveChange(e.target.value)}
              onBlur={() => onConsecutiveChange(String(parseClampedInt(consecutiveThresholdDraft, 1, 1, 20)))}
              className={`${fieldCls} font-mono`}
            />
          </div>
          <div>
            <label htmlFor="sched-cooldown-mins" className="mb-1 block text-[10.5px] text-weak">
              {tr(en, "scheduler.cooldownMin")}
            </label>
            <input
              id="sched-cooldown-mins"
              type="number"
              min={0}
              max={10080}
              value={cooldownMinsDraft}
              onChange={(e) => onCooldownChange(e.target.value)}
              onBlur={() => onCooldownChange(String(parseClampedInt(cooldownMinsDraft, 0, 0, 10080)))}
              className={`${fieldCls} font-mono`}
            />
          </div>
          <div>
            <label htmlFor="sched-quiet-start" className="mb-1 block text-[10.5px] text-weak">
              {tr(en, "scheduler.quietStartHhMm")}
            </label>
            <input
              id="sched-quiet-start"
              type="text"
              placeholder="23:00"
              value={quietHoursStart}
              onChange={(e) => onQuietStartChange(e.target.value)}
              className={`${fieldCls} font-mono`}
            />
          </div>
          <div>
            <label htmlFor="sched-quiet-end" className="mb-1 block text-[10.5px] text-weak">
              {tr(en, "scheduler.quietEndHhMm")}
            </label>
            <input
              id="sched-quiet-end"
              type="text"
              placeholder="07:00"
              value={quietHoursEnd}
              onChange={(e) => onQuietEndChange(e.target.value)}
              className={`${fieldCls} font-mono`}
            />
          </div>
        </div>

        <label className="flex cursor-pointer items-center justify-between gap-3 border-t border-edge pt-2.5 text-[11px] text-neutral-300">
          <span>{tr(en, "scheduler.sendRecoveryNotificationWhenStatus")}</span>
          <input
            type="checkbox"
            className="conch-switch conch-switch-ok shrink-0"
            checked={notifyOnRecovery}
            onChange={(e) => onNotifyOnRecoveryChange(e.target.checked)}
          />
        </label>
      </div>

      {/* Webhook Channels */}
      <div className="space-y-2">
        <div className="flex items-center justify-between gap-2">
          <span className="text-[11px] font-medium text-neutral-300">
            {tr(en, "scheduler.webhookChannels")}
          </span>
          <span className="font-mono text-[10px] text-weak tabular-nums">
            {webhookIds.length} / {webhooks.length}
          </span>
        </div>
        {webhooks.length === 0 ? (
          <p className="rounded-lg border border-dashed border-edge px-3 py-2.5 text-[11px] text-weak">
            {tr(en, "scheduler.noWebhookChannelsConfiguredYet")}
          </p>
        ) : (
          <div className="flex flex-wrap gap-1.5">
            {webhooks.map((ch) => {
              const checked = webhookIds.includes(ch.id);
              return (
                <button
                  key={ch.id}
                  type="button"
                  aria-pressed={checked}
                  onClick={() => onToggleWebhook(ch.id)}
                  className={`inline-flex items-center gap-1.5 rounded-md border px-2.5 py-1 text-[11px] transition-colors ${
                    checked
                      ? "border-white/[0.22] bg-raised font-medium text-neutral-100"
                      : "border-edge bg-panel text-weak hover:border-white/[0.16] hover:text-neutral-200"
                  }`}
                >
                  <span
                    aria-hidden="true"
                    className={`flex h-3.5 w-3.5 items-center justify-center rounded-full ${
                      checked ? "bg-neutral-200 text-bg" : "bg-white/[0.06] text-transparent"
                    }`}
                  >
                    <Check size={9} strokeWidth={2.75} />
                  </span>
                  <span>
                    {ch.name} ({ch.kind}){!ch.enabled ? tr(en, "scheduler.paused") : ""}
                  </span>
                </button>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}
