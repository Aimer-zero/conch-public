import { Check, Copy } from "lucide-react";
import { useI18n } from "../../../lib/i18n";

import type { ReactNode } from "react";
import { useAssistCopy } from "./useAssistCopy";
const SYSTEMD_INSTALL_CMD =
  "sudo install -m 0755 conch-relay /usr/local/bin/conch-relay && sudo cp conch-relay.service.example /etc/systemd/system/conch-relay.service && sudo systemctl enable --now conch-relay";
const CADDYFILE_SNIPPET = "relay.example.com {\n  reverse_proxy 127.0.0.1:8787\n}";

const RELAY_SETUP_SUBTABS = [
  { id: "serverless", labelKey: "assist.relaySub.serverless" },
  { id: "baremetal", labelKey: "assist.relaySub.baremetal" },
  { id: "docker", labelKey: "assist.relaySub.docker" },
] as const;

type RelaySetupSubTab = "serverless" | "baremetal" | "docker";
export function AssistRelayGuide({
  controllerPublicKey,
  localPort,
  relaySetupTab,
  setRelaySetupTab,
  controllerIdentity,
  relayControl,
  displayedError,
  onBack,
}: {
  controllerPublicKey: string | null;
  localPort: number;
  relaySetupTab: RelaySetupSubTab;
  setRelaySetupTab: (tab: RelaySetupSubTab) => void;
  controllerIdentity: ReactNode;
  relayControl: ReactNode;
  displayedError: string | null | undefined;
  onBack: () => void;
}) {
  const { t } = useI18n();
  const { copiedKey, handleCopy } = useAssistCopy();
  const keyPlaceholder = controllerPublicKey || "<YOUR_ED25519_PUBLIC_KEY>";

  const tunnelCmd = `cloudflared tunnel --url http://127.0.0.1:${localPort}`;
  const baremetalRelayCmd = `./conch-relay --bind 0.0.0.0:8787 --tls-cert /etc/ssl/fullchain.pem --tls-key /etc/ssl/privkey.pem --allow-controller-key "${keyPlaceholder}"`;
  const dockerRelayCmd = `docker run -d --name conch-relay -p 127.0.0.1:8787:8787 conch-relay --bind 0.0.0.0:8787 --allow-controller-key "${keyPlaceholder}"`;

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-6 py-5">
      <div className="mx-auto w-full max-w-3xl space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div role="tablist" className="inline-flex flex-wrap rounded-md border border-edge bg-bg p-0.5">
            {RELAY_SETUP_SUBTABS.map((sub) => (
              <button
                key={sub.id}
                type="button"
                role="tab"
                aria-selected={relaySetupTab === sub.id}
                onClick={() => setRelaySetupTab(sub.id)}
                className={`rounded px-2.5 py-1 text-[11px] transition-colors ${
                  relaySetupTab === sub.id
                    ? "bg-raised font-medium text-neutral-100"
                    : "text-weak hover:text-neutral-200"
                }`}
              >
                {t(sub.labelKey)}
              </button>
            ))}
          </div>
          {controllerIdentity}
        </div>

        {relaySetupTab === "serverless" && (
          <div className="space-y-3">
            {relayControl}

            <div className="space-y-2 rounded-lg border border-edge bg-bg p-3">
              <div className="flex items-center justify-between gap-2">
                <span className="text-xs font-medium text-neutral-100">{t("assist.relayTunnelTitle")}</span>
                <button
                  type="button"
                  onClick={() => void handleCopy(tunnelCmd, "tunnelCmd")}
                  className="inline-flex items-center gap-1 rounded-md border border-edge bg-panel px-2 py-1 text-[10px] text-neutral-200 transition-colors hover:bg-raised"
                >
                  {copiedKey === "tunnelCmd" ? (
                    <Check size={11} aria-hidden="true" />
                  ) : (
                    <Copy size={11} aria-hidden="true" />
                  )}
                  <span>{copiedKey === "tunnelCmd" ? t("assist.copied") : t("assist.copyRelayCmd")}</span>
                </button>
              </div>
              <pre className="overflow-x-auto whitespace-pre-wrap [overflow-wrap:anywhere] rounded-md border border-edge bg-panel px-2.5 py-2 font-mono text-[11px] text-neutral-200 select-text">
                {tunnelCmd}
              </pre>
            </div>
          </div>
        )}

        {relaySetupTab === "baremetal" && (
          <div className="space-y-3">
            <div className="space-y-2 rounded-lg border border-edge bg-bg p-3">
              <div className="flex items-center justify-between gap-2">
                <span className="text-xs font-medium text-neutral-100">
                  {t("assist.relayBaremetalTitle")}
                </span>
                <button
                  type="button"
                  onClick={() => void handleCopy(baremetalRelayCmd, "baremetalCmd")}
                  className="inline-flex items-center gap-1 rounded-md border border-edge bg-panel px-2 py-1 text-[10px] text-neutral-200 transition-colors hover:bg-raised"
                >
                  {copiedKey === "baremetalCmd" ? (
                    <Check size={11} aria-hidden="true" />
                  ) : (
                    <Copy size={11} aria-hidden="true" />
                  )}
                  <span>{copiedKey === "baremetalCmd" ? t("assist.copied") : t("assist.copyRelayCmd")}</span>
                </button>
              </div>
              <pre className="overflow-x-auto whitespace-pre-wrap [overflow-wrap:anywhere] rounded-md border border-edge bg-panel px-2.5 py-2 font-mono text-[11px] text-neutral-200 select-text">
                {baremetalRelayCmd}
              </pre>
            </div>

            <div className="space-y-2 rounded-lg border border-edge bg-bg p-3">
              <div className="flex items-center justify-between gap-2">
                <span className="text-xs font-medium text-neutral-100">{t("assist.relaySystemdTitle")}</span>
                <button
                  type="button"
                  onClick={() => void handleCopy(SYSTEMD_INSTALL_CMD, "systemdCmd")}
                  className="inline-flex items-center gap-1 rounded-md border border-edge bg-panel px-2 py-1 text-[10px] text-neutral-200 transition-colors hover:bg-raised"
                >
                  {copiedKey === "systemdCmd" ? (
                    <Check size={11} aria-hidden="true" />
                  ) : (
                    <Copy size={11} aria-hidden="true" />
                  )}
                  <span>{copiedKey === "systemdCmd" ? t("assist.copied") : t("assist.copyRelayCmd")}</span>
                </button>
              </div>
              <pre className="overflow-x-auto whitespace-pre-wrap [overflow-wrap:anywhere] rounded-md border border-edge bg-panel px-2.5 py-2 font-mono text-[11px] text-neutral-200 select-text">
                {SYSTEMD_INSTALL_CMD}
              </pre>
            </div>
          </div>
        )}

        {relaySetupTab === "docker" && (
          <div className="space-y-3">
            <div className="space-y-2 rounded-lg border border-edge bg-bg p-3">
              <div className="flex items-center justify-between gap-2">
                <span className="text-xs font-medium text-neutral-100">{t("assist.relayDockerTitle")}</span>
                <button
                  type="button"
                  onClick={() => void handleCopy(dockerRelayCmd, "dockerRelay")}
                  className="inline-flex items-center gap-1 rounded-md border border-edge bg-panel px-2 py-1 text-[10px] text-neutral-200 transition-colors hover:bg-raised"
                >
                  {copiedKey === "dockerRelay" ? (
                    <Check size={11} aria-hidden="true" />
                  ) : (
                    <Copy size={11} aria-hidden="true" />
                  )}
                  <span>{copiedKey === "dockerRelay" ? t("assist.copied") : t("assist.copyRelayCmd")}</span>
                </button>
              </div>
              <pre className="overflow-x-auto whitespace-pre-wrap [overflow-wrap:anywhere] rounded-md border border-edge bg-panel px-2.5 py-2 font-mono text-[11px] text-neutral-200 select-text">
                {dockerRelayCmd}
              </pre>
            </div>

            <div className="space-y-2 rounded-lg border border-edge bg-bg p-3">
              <div className="flex items-center justify-between gap-2">
                <span className="text-xs font-medium text-neutral-100">{t("assist.relayCaddyTitle")}</span>
                <button
                  type="button"
                  onClick={() => void handleCopy(CADDYFILE_SNIPPET, "caddyfile")}
                  className="inline-flex items-center gap-1 rounded-md border border-edge bg-panel px-2 py-1 text-[10px] text-neutral-200 transition-colors hover:bg-raised"
                >
                  {copiedKey === "caddyfile" ? (
                    <Check size={11} aria-hidden="true" />
                  ) : (
                    <Copy size={11} aria-hidden="true" />
                  )}
                  <span>{copiedKey === "caddyfile" ? t("assist.copied") : t("assist.copyRelayCmd")}</span>
                </button>
              </div>
              <pre className="overflow-x-auto whitespace-pre-wrap rounded-md border border-edge bg-panel px-2.5 py-2 font-mono text-[11px] text-neutral-200 select-text">
                {CADDYFILE_SNIPPET}
              </pre>
            </div>
          </div>
        )}

        {displayedError && (
          <p
            role="alert"
            className="rounded-md border border-danger/35 bg-danger/10 px-3 py-2 text-xs text-danger"
          >
            {displayedError}
          </p>
        )}

        <div className="flex justify-end pt-1">
          <button
            type="button"
            onClick={onBack}
            className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-3.5 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white"
          >
            <span>{t("assist.backToConnect")}</span>
          </button>
        </div>
      </div>
    </div>
  );
}
export function AssistProbeGuide({
  controllerPublicKey,
  onBack,
}: {
  controllerPublicKey: string | null;
  onBack: () => void;
}) {
  const { t } = useI18n();
  const { copiedKey, handleCopy } = useAssistCopy();
  const keyPlaceholder = controllerPublicKey || "<YOUR_ED25519_PUBLIC_KEY>";
  const probeBareCmd = `./conch-probe join <CODE> --relay <RELAY_URL> --allow-log /var/log/nginx --trust-key "${keyPlaceholder}"`;
  const probeDbCmd = `export MYSQL_RO_DSN="mysql://diag_ro:PASS@127.0.0.1:3306/app" && ./conch-probe join <CODE> --relay <RELAY_URL> --role db --db-env prod_mysql=MYSQL_RO_DSN --trust-key "${keyPlaceholder}"`;
  const probeClusterCmd = `# app-01\n./conch-probe join <CODE> --relay <RELAY_URL> --role app --label app-01 --trust-key "${keyPlaceholder}"\n# db-01\n./conch-probe join <CODE> --relay <RELAY_URL> --role db --label db-01 --db-env prod_mysql=MYSQL_RO_DSN --trust-key "${keyPlaceholder}"`;

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-6 py-5">
      <div className="mx-auto w-full max-w-3xl space-y-3">
        {[
          {
            key: "probeBare" as const,
            titleKey: "assist.probeSceneBareTitle",
            cmd: probeBareCmd,
          },
          {
            key: "probeDb" as const,
            titleKey: "assist.probeSceneDbTitle",
            cmd: probeDbCmd,
          },
          {
            key: "probeCluster" as const,
            titleKey: "assist.probeSceneClusterTitle",
            cmd: probeClusterCmd,
          },
        ].map((scene) => (
          <div key={scene.key} className="space-y-1.5 rounded-lg border border-edge bg-panel p-3.5">
            <div className="flex items-center justify-between gap-2">
              <span className="text-xs font-medium text-neutral-100">{t(scene.titleKey)}</span>
              <button
                type="button"
                onClick={() => void handleCopy(scene.cmd, scene.key)}
                className="inline-flex shrink-0 items-center gap-1 rounded-md border border-edge bg-bg px-2 py-1 text-[10px] text-neutral-200 transition-colors hover:bg-raised"
              >
                {copiedKey === scene.key ? (
                  <Check size={11} aria-hidden="true" />
                ) : (
                  <Copy size={11} aria-hidden="true" />
                )}
                <span>{copiedKey === scene.key ? t("assist.copied") : t("assist.copyCmd")}</span>
              </button>
            </div>
            <pre className="overflow-x-auto whitespace-pre-wrap [overflow-wrap:anywhere] rounded-md border border-edge bg-bg px-2.5 py-2 font-mono text-[10px] leading-relaxed text-neutral-200 select-text">
              {scene.cmd}
            </pre>
          </div>
        ))}

        <div className="flex justify-end pt-1">
          <button
            type="button"
            onClick={onBack}
            className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-3.5 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white"
          >
            <span>{t("assist.backToConnect")}</span>
          </button>
        </div>
      </div>
    </div>
  );
}
