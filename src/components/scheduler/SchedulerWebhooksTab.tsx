import { tr } from "../../lib/i18n";
import { useCallback, useEffect, useState } from "react";
import { Pencil, Send, ShieldCheck, Trash2 } from "lucide-react";
import { ipc, type WebhookChannel, type WebhookChannelInput, type WebhookKind } from "../../lib/ipc";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";

const DEFAULT_CUSTOM_TEMPLATE =
  '{"job":"{{job}}","status":"{{status}}","summary":"{{summary}}","time":"{{time}}"}';

const TEMPLATE_VAR_CHIPS = ["{{job}}", "{{status}}", "{{summary}}", "{{time}}"] as const;

export function webhookKindLabel(kind: WebhookKind, en: boolean): string {
  switch (kind) {
    case "feishu":
      return tr(en, "scheduler.feishuLarkRichCard");
    case "dingtalk":
      return tr(en, "scheduler.dingtalk");
    case "wecom":
      return tr(en, "scheduler.wecom");
    case "slack":
      return tr(en, "scheduler.slackBlockKit");
    case "pagerduty":
      return tr(en, "scheduler.pagerdutyEventsApiV2");
    case "discord":
      return "Discord";
    case "teams":
      return "Microsoft Teams";
    case "telegram":
      return "Telegram Bot";
    case "custom":
      return tr(en, "scheduler.customTemplateWebhook");
    default:
      return tr(en, "scheduler.genericWebhook");
  }
}

function webhookFeatureBadge(kind: WebhookKind, en: boolean): string | null {
  switch (kind) {
    case "feishu":
      return "Rich Card";
    case "slack":
      return "Block Kit";
    case "pagerduty":
      return "Events API v2";
    case "telegram":
      return "Bot API";
    case "custom":
      return tr(en, "scheduler.customJson");
    default:
      return null;
  }
}

function secretPlaceholder(kind: WebhookKind, editId: string | null, en: boolean): string {
  if (editId) {
    return tr(en, "scheduler.leaveBlankToKeepExisting");
  }
  switch (kind) {
    case "pagerduty":
      return tr(en, "scheduler.pagerdutyEventsApiV2Routing");
    case "telegram":
      return tr(en, "scheduler.telegramBotTokenEG");
    case "discord":
      return "https://discord.com/api/webhooks/...";
    case "teams":
      return "https://...webhook.office.com/webhookb2/...";
    case "slack":
      return "https://hooks.slack.com/services/...";
    case "custom":
      return "https://alerts.example.com/webhook";
    default:
      return "https://open.feishu.cn/open-apis/bot/v2/hook/...";
  }
}

interface Props {
  webhooks: WebhookChannel[];
  en: boolean;
  onReload: () => Promise<void>;
  onUpdateWebhooks: (updater: (prev: WebhookChannel[]) => WebhookChannel[]) => void;
  onRequestDelete: (ch: WebhookChannel) => void;
}

export function SchedulerWebhooksTab({ webhooks, en, onReload, onUpdateWebhooks, onRequestDelete }: Props) {
  const push = useToastStore((s) => s.push);

  const [whEditId, setWhEditId] = useState<string | null>(null);
  const [whName, setWhName] = useState("");
  const [whKind, setWhKind] = useState<WebhookKind>("feishu");
  const [whUrl, setWhUrl] = useState("");
  const [whEnabled, setWhEnabled] = useState(true);
  const [whChatId, setWhChatId] = useState("");
  const [whCustomTemplate, setWhCustomTemplate] = useState(DEFAULT_CUSTOM_TEMPLATE);
  const [whHmacSecret, setWhHmacSecret] = useState("");
  const [whSaving, setWhSaving] = useState(false);
  const [whTestingId, setWhTestingId] = useState<string | null>(null);

  const resetWebhookForm = useCallback(() => {
    setWhEditId(null);
    setWhName("");
    setWhKind("feishu");
    setWhUrl("");
    setWhEnabled(true);
    setWhChatId("");
    setWhCustomTemplate(DEFAULT_CUSTOM_TEMPLATE);
    setWhHmacSecret("");
  }, []);

  useEffect(() => {
    if (whEditId && !webhooks.some((w) => w.id === whEditId)) {
      resetWebhookForm();
    }
  }, [webhooks, whEditId, resetWebhookForm]);

  const handleSaveWebhook = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!whName.trim() || (!whEditId && !whUrl.trim())) return;
    if (whKind === "telegram" && !whChatId.trim()) {
      push("error", tr(en, "scheduler.telegramBotRequiresAChat"));
      return;
    }
    setWhSaving(true);
    try {
      const editingChannel = whEditId ? webhooks.find((w) => w.id === whEditId) : undefined;
      const extraConfig: Record<string, string> = { ...(editingChannel?.extraConfig ?? {}) };
      if (whKind === "telegram") {
        if (whChatId.trim()) {
          extraConfig.chat_id = whChatId.trim();
        } else {
          delete extraConfig.chat_id;
        }
      }
      const trimmedSecretOrUrl = whUrl.trim();
      let resolvedUrl: string | undefined;
      let resolvedRoutingKey: string | undefined;
      if (trimmedSecretOrUrl) {
        if (whKind === "pagerduty" && !/^https?:\/\//i.test(trimmedSecretOrUrl)) {
          resolvedUrl = "https://events.pagerduty.com/v2/enqueue";
          resolvedRoutingKey = trimmedSecretOrUrl;
        } else if (whKind === "telegram" && !/^https?:\/\//i.test(trimmedSecretOrUrl)) {
          resolvedUrl = `https://api.telegram.org/bot${trimmedSecretOrUrl}/sendMessage`;
        } else {
          resolvedUrl = trimmedSecretOrUrl;
        }
      }
      const payload: WebhookChannelInput = {
        ...(whEditId ? { id: whEditId } : {}),
        name: whName.trim(),
        kind: whKind,
        ...(resolvedUrl ? { url: resolvedUrl } : {}),
        ...(resolvedRoutingKey ? { routingKey: resolvedRoutingKey } : {}),
        enabled: whEnabled,
        ...(whKind === "custom" && whCustomTemplate.trim()
          ? { customTemplate: whCustomTemplate.trim() }
          : {}),
        ...(whKind === "custom" && whHmacSecret.trim() ? { hmacSecret: whHmacSecret.trim() } : {}),
        ...(editingChannel?.customHeaders && Object.keys(editingChannel.customHeaders).length > 0
          ? { customHeaders: editingChannel.customHeaders }
          : {}),
        ...(Object.keys(extraConfig).length > 0 ? { extraConfig } : {}),
      };
      await ipc.schedulerWebhookSave(payload);
      resetWebhookForm();
      push(
        "success",
        whEditId ? tr(en, "scheduler.webhookChannelUpdated") : tr(en, "scheduler.webhookSavedToOsKeychain"),
      );
      await onReload();
    } catch (err) {
      push("error", String(err));
    } finally {
      setWhSaving(false);
    }
  };

  const handleToggleWebhook = async (ch: WebhookChannel) => {
    try {
      const updated = await ipc.schedulerWebhookSave({
        id: ch.id,
        name: ch.name,
        kind: ch.kind,
        enabled: !ch.enabled,
        ...(ch.customTemplate ? { customTemplate: ch.customTemplate } : {}),
        ...(ch.customHeaders ? { customHeaders: ch.customHeaders } : {}),
        ...(ch.extraConfig ? { extraConfig: ch.extraConfig } : {}),
      });
      onUpdateWebhooks((prev) => prev.map((x) => (x.id === ch.id ? updated : x)));
    } catch (err) {
      push("error", String(err));
    }
  };

  const handleTestWebhook = async (ch: WebhookChannel) => {
    setWhTestingId(ch.id);
    try {
      const msg = await ipc.schedulerWebhookTest(ch.id);
      push("success", msg);
    } catch (err) {
      push("error", String(err));
    } finally {
      setWhTestingId(null);
    }
  };

  const insertTemplateChip = (chip: string) => {
    setWhCustomTemplate((cur) => (cur ? `${cur}${chip}` : chip));
  };

  const featureBadge = webhookFeatureBadge(whKind, en);

  return (
    <div className="mx-auto max-w-3xl space-y-5">
      <form
        onSubmit={(e) => void handleSaveWebhook(e)}
        className="space-y-4 rounded-lg border border-edge bg-panel p-4"
      >
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-edge pb-3">
          <div className="flex items-center gap-2">
            <h2 className="text-xs font-semibold text-neutral-100">
              {whEditId ? tr(en, "scheduler.editWebhookChannel") : tr(en, "scheduler.addWebhookChannel")}
            </h2>
            {featureBadge && (
              <span className="rounded bg-raised px-1.5 py-0.5 text-[10px] font-medium text-neutral-300">
                {featureBadge}
              </span>
            )}
          </div>
          <span className="inline-flex items-center gap-1 rounded border border-ok/25 bg-ok/10 px-2 py-0.5 text-[10.5px] text-ok">
            <ShieldCheck size={11} aria-hidden="true" />
            {tr(en, "scheduler.secretsStoredOnlyInOs")}
          </span>
        </div>

        <div className="grid gap-3 sm:grid-cols-2">
          <div className="space-y-1">
            <span className="block text-[11px] text-weak">{tr(en, "scheduler.channelName")}</span>
            <input
              aria-label={tr(en, "scheduler.channelName2")}
              value={whName}
              onChange={(e) => setWhName(e.target.value)}
              placeholder={tr(en, "scheduler.channelNameEGOps")}
              className="conch-input-glass h-8 w-full rounded-md px-2.5 text-xs text-neutral-100 placeholder:text-weak/75"
            />
          </div>
          <div className="space-y-1">
            <span className="block text-[11px] text-weak">{tr(en, "scheduler.providerType")}</span>
            <Select
              aria-label={tr(en, "scheduler.webhookProvider")}
              className="w-full"
              value={whKind}
              onValueChange={(v) => setWhKind(v as WebhookKind)}
              options={[
                { value: "feishu", label: webhookKindLabel("feishu", en) },
                { value: "dingtalk", label: webhookKindLabel("dingtalk", en) },
                { value: "wecom", label: webhookKindLabel("wecom", en) },
                { value: "slack", label: webhookKindLabel("slack", en) },
                { value: "pagerduty", label: webhookKindLabel("pagerduty", en) },
                { value: "discord", label: webhookKindLabel("discord", en) },
                { value: "teams", label: webhookKindLabel("teams", en) },
                { value: "telegram", label: webhookKindLabel("telegram", en) },
                { value: "custom", label: webhookKindLabel("custom", en) },
              ]}
            />
          </div>
        </div>

        {whKind === "telegram" && (
          <div className="grid gap-3 sm:grid-cols-2">
            <input
              aria-label={tr(en, "scheduler.telegramBotToken")}
              type="password"
              value={whUrl}
              onChange={(e) => setWhUrl(e.target.value)}
              placeholder={secretPlaceholder("telegram", whEditId, en)}
              className="conch-input-glass h-8 w-full rounded-md px-2.5 font-mono text-xs text-neutral-100 placeholder:text-weak/75"
            />
            <input
              aria-label={tr(en, "scheduler.telegramChatId")}
              value={whChatId}
              onChange={(e) => setWhChatId(e.target.value)}
              placeholder={tr(en, "scheduler.chatIdEG1001234567890")}
              className="conch-input-glass h-8 w-full rounded-md px-2.5 font-mono text-xs text-neutral-100 placeholder:text-weak/75"
            />
          </div>
        )}

        {whKind !== "telegram" && (
          <div className="flex gap-2">
            <input
              aria-label={whKind === "pagerduty" ? "PagerDuty Routing Key" : tr(en, "scheduler.webhookUrl")}
              type="password"
              value={whUrl}
              onChange={(e) => setWhUrl(e.target.value)}
              placeholder={secretPlaceholder(whKind, whEditId, en)}
              className="conch-input-glass h-8 min-w-0 flex-1 rounded-md px-2.5 font-mono text-xs text-neutral-100 placeholder:text-weak/75"
            />
          </div>
        )}

        {whKind === "custom" && (
          <div className="space-y-2.5 border-t border-edge pt-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-[11px] font-medium text-neutral-200">
                {tr(en, "scheduler.jsonPayloadTemplate")}
              </span>
              <div className="flex flex-wrap items-center gap-1">
                {TEMPLATE_VAR_CHIPS.map((chip) => (
                  <button
                    key={chip}
                    type="button"
                    onClick={() => insertTemplateChip(chip)}
                    className="rounded bg-raised px-2 py-0.5 font-mono text-[10px] text-neutral-200 transition-colors hover:bg-white/[0.14]"
                  >
                    {chip}
                  </button>
                ))}
              </div>
            </div>
            <textarea
              aria-label={tr(en, "scheduler.customJsonPayloadTemplate")}
              rows={3}
              value={whCustomTemplate}
              onChange={(e) => setWhCustomTemplate(e.target.value)}
              className="conch-input-glass w-full rounded-md px-2.5 py-2 font-mono text-[11px] text-neutral-100"
            />
            <input
              aria-label={tr(en, "scheduler.hmacSecretOptional")}
              type="password"
              value={whHmacSecret}
              onChange={(e) => setWhHmacSecret(e.target.value)}
              placeholder={tr(en, "scheduler.optionalHmacSha256SigningSecret")}
              className="conch-input-glass h-8 w-full rounded-md px-2.5 font-mono text-xs text-neutral-100 placeholder:text-weak/75"
            />
          </div>
        )}

        <div className="flex items-center justify-end gap-2 border-t border-edge pt-3">
          {whEditId && (
            <button
              type="button"
              onClick={resetWebhookForm}
              className="shrink-0 rounded-md border border-edge bg-bg px-3 py-1.5 text-xs text-weak transition-colors hover:bg-raised hover:text-neutral-100"
            >
              {tr(en, "common.cancel")}
            </button>
          )}
          <button
            type="submit"
            disabled={
              whSaving ||
              !whName.trim() ||
              (!whEditId && !whUrl.trim()) ||
              (whKind === "telegram" && !whChatId.trim())
            }
            className="shrink-0 rounded-md bg-neutral-100 px-3.5 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white disabled:opacity-50"
          >
            {whSaving
              ? tr(en, "common.saving")
              : whEditId
                ? tr(en, "scheduler.update")
                : tr(en, "scheduler.add")}
          </button>
        </div>
      </form>

      {webhooks.length === 0 ? (
        <div className="rounded-lg border border-edge bg-panel py-10 text-center text-xs text-weak">
          {tr(en, "scheduler.noWebhookChannelsConfiguredYet2")}
        </div>
      ) : (
        <div className="divide-y divide-edge overflow-hidden rounded-lg border border-edge bg-panel">
          {webhooks.map((ch) => {
            const badge = webhookFeatureBadge(ch.kind, en);
            return (
              <div
                key={ch.id}
                className="flex flex-wrap items-center justify-between gap-3 px-4 py-3 transition-colors hover:bg-white/[0.025]"
              >
                <div>
                  <div className="flex flex-wrap items-center gap-2 text-xs font-semibold text-neutral-100">
                    <span className={`h-2 w-2 rounded-full ${ch.enabled ? "bg-ok" : "bg-neutral-600"}`} />
                    <span>{ch.name}</span>
                    {badge && (
                      <span className="rounded bg-raised px-1.5 py-0.5 text-[10px] font-normal text-neutral-300">
                        {badge}
                      </span>
                    )}
                    {ch.extraConfig?.chat_id && (
                      <span className="rounded bg-bg px-1.5 py-0.5 font-mono text-[10px] font-normal text-weak">
                        chat_id: {ch.extraConfig.chat_id}
                      </span>
                    )}
                  </div>
                  <div className="mt-1 text-[11px] text-weak">
                    {webhookKindLabel(ch.kind, en)} · {tr(en, "scheduler.secretStoredInOsKeychain")}
                  </div>
                </div>
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    disabled={whTestingId === ch.id}
                    onClick={() => void handleTestWebhook(ch)}
                    className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] text-neutral-200 transition-colors hover:border-white/[0.2] hover:bg-raised disabled:opacity-50"
                  >
                    <Send size={11} aria-hidden="true" />
                    {whTestingId === ch.id ? tr(en, "scheduler.sending") : tr(en, "scheduler.test")}
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleToggleWebhook(ch)}
                    className="rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] text-weak transition-colors hover:border-white/[0.16] hover:bg-raised hover:text-neutral-100"
                  >
                    {ch.enabled ? tr(en, "common.disable") : tr(en, "common.enable")}
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setWhEditId(ch.id);
                      setWhName(ch.name);
                      setWhKind(ch.kind);
                      setWhUrl("");
                      setWhEnabled(ch.enabled);
                      setWhChatId(ch.extraConfig?.chat_id ?? "");
                      setWhCustomTemplate(ch.customTemplate ?? DEFAULT_CUSTOM_TEMPLATE);
                      setWhHmacSecret("");
                    }}
                    aria-label={tr(en, "scheduler.editWebhook")}
                    className="rounded-md p-1.5 text-weak transition-colors hover:bg-raised hover:text-neutral-100"
                  >
                    <Pencil size={13} />
                  </button>
                  <button
                    type="button"
                    onClick={() => onRequestDelete(ch)}
                    aria-label={tr(en, "scheduler.deleteWebhook")}
                    className="rounded-md p-1.5 text-weak transition-colors hover:bg-danger/15 hover:text-danger"
                  >
                    <Trash2 size={13} />
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
