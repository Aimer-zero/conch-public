import { useEffect, useRef, useState } from "react";
import { Database, Puzzle, RefreshCw, ShieldCheck, X } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import type { KubeResourceKind, KubeScope } from "../../lib/kube";
import {
  executeExtensionTarget,
  notifyExtensionsChanged,
  useInstalledExtensions,
} from "../../lib/extensionsRuntime";
import { workspaceToolsIpc } from "../../lib/workspaceToolsIpc";

const ALLOWED_BRIDGE_KINDS: Record<string, KubeResourceKind | "pods" | "deployments"> = {
  pods: "pods",
  deployments: "deployments",
  nodes: "nodes",
  services: "services",
  events: "events",
  ingresses: "ingresses",
  namespaces: "namespaces",
};

const CONCH_THEME_STYLE = `<style>:root{--conch-bg:#0e0e10;--conch-sidebar:#111113;--conch-panel:#151518;--conch-edge:#232328;--conch-text:#e5e5e7;--conch-weak:#a1a1aa;--conch-accent:#a1a1aa;--conch-ok:#4cc38a;--conch-warn:#d99b52;--conch-danger:#e56b6f;}</style>`;

function injectThemeTokens(html: string): string {
  if (html.includes("</head>")) {
    return html.replace("</head>", `${CONCH_THEME_STYLE}</head>`);
  }
  return `${CONCH_THEME_STYLE}${html}`;
}

export function KubeExtensionPageView({
  extensionId,
  pageId,
  clusterName,
  namespace,
  scope,
  onClose,
}: {
  extensionId: string;
  pageId: string;
  clusterName: string;
  namespace: string;
  scope?: KubeScope;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const extensions = useInstalledExtensions();
  const ext = extensions.find((item) => item.manifest.id === extensionId);
  const page = ext?.manifest.pages?.find((p) => p.id === pageId);
  const grantedPermissions = ext?.manifest.permissions ?? [];

  const [html, setHtml] = useState<string>("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [reloadTick, setReloadTick] = useState(0);
  const iframeRef = useRef<HTMLIFrameElement>(null);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError("");
    void workspaceToolsIpc
      .extensionsReadPageHtml(extensionId, pageId)
      .then((raw) => {
        if (!active) return;
        setHtml(injectThemeTokens(raw));
      })
      .catch((err) => {
        if (!active) return;
        setError(String(err));
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [extensionId, pageId, reloadTick]);

  // Listen to strictly validated navigation requests from the sandboxed iframe
  useEffect(() => {
    const onMessage = (event: MessageEvent) => {
      if (!iframeRef.current || event.source !== iframeRef.current.contentWindow) return;
      const data = event.data;
      if (!data || typeof data !== "object") return;
      if (data.type === "conch:navigate" && typeof data.url === "string") {
        executeExtensionTarget(extensionId, data.url);
      } else if (data.type === "conch:kube:list" && typeof data.kind === "string") {
        const reqId = String(data.requestId ?? "");
        const kind = data.kind.trim();
        const perm = `kube:read:${kind}`;
        const reply = (payload: Record<string, unknown>) => {
          iframeRef.current?.contentWindow?.postMessage(
            { type: "conch:kube:result", requestId: reqId, ...payload },
            "*",
          );
        };
        if (!ALLOWED_BRIDGE_KINDS[kind] || !grantedPermissions.includes(perm)) {
          reply({ ok: false, error: `Permission denied: ${perm}` });
          return;
        }
        if (!scope) {
          reply({ ok: false, error: "No active cluster scope" });
          return;
        }
        void (async () => {
          try {
            let items: unknown[] = [];
            if (kind === "pods") {
              const p = await ipc.kubePods(scope);
              items = p?.items ?? [];
            } else if (kind === "deployments") {
              const d = await ipc.kubeDeployments(scope);
              items = d?.items ?? [];
            } else {
              const r = await ipc.kubeResources(scope, kind as KubeResourceKind);
              items = r?.items ?? [];
            }
            reply({ ok: true, kind, items: items.slice(0, 100) });
          } catch (err) {
            reply({ ok: false, error: String(err) });
          }
        })();
      } else if (data.type === "conch:error" && typeof data.message === "string") {
        void workspaceToolsIpc
          .extensionsReportCrash(extensionId, data.message)
          .then((next) => notifyExtensionsChanged(next))
          .catch(() => {});
        setError(data.message);
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [extensionId, grantedPermissions, scope]);

  const sendContext = () => {
    iframeRef.current?.contentWindow?.postMessage(
      {
        type: "conch:context",
        cluster: clusterName,
        namespace,
        permissions: grantedPermissions,
        theme: "pure-ink-black",
      },
      "*",
    );
  };

  useEffect(() => {
    if (!loading && html) {
      sendContext();
    }
  }, [clusterName, namespace, loading, html]);

  return (
    <section
      aria-label={page?.title ?? extensionId}
      className="flex h-full min-h-[560px] w-full flex-col bg-bg text-xs"
    >
      <header className="flex h-10 shrink-0 items-center justify-between gap-2 border-b border-edge bg-sidebar px-4">
        <div className="flex min-w-0 items-center gap-2">
          <Puzzle size={14} className="shrink-0 text-neutral-300" aria-hidden="true" />
          <h3 className="truncate font-medium text-neutral-100">{page?.title ?? pageId}</h3>
          <span className="rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[10px] text-weak">
            {ext?.manifest.name ?? extensionId}
          </span>
          <span className="inline-flex items-center gap-1 rounded border border-ok/30 bg-ok/10 px-1.5 py-0.5 text-[10px] text-ok">
            <ShieldCheck size={10} aria-hidden="true" />
            {t("extensions.sandboxedBadge")}
          </span>
          {grantedPermissions.length > 0 && (
            <span
              className="inline-flex items-center gap-1 rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[10px] text-neutral-300"
              title={`${t("extBridge.permissionsLabel")}: ${grantedPermissions.join(", ")}`}
            >
              <Database size={10} aria-hidden="true" />
              {t("extBridge.bridgeBadge")} ({grantedPermissions.length})
            </span>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-1">
          <button
            type="button"
            className="toolbar-button"
            title={t("common.refresh")}
            onClick={() => setReloadTick((n) => n + 1)}
          >
            <RefreshCw size={12} className={loading ? "animate-spin" : ""} aria-hidden="true" />
          </button>
          <button type="button" className="toolbar-button" aria-label={t("common.close")} onClick={onClose}>
            <X size={14} aria-hidden="true" />
          </button>
        </div>
      </header>
      {error ? (
        <div className="m-4 rounded-lg border border-danger/35 bg-danger/10 p-4 text-danger">{error}</div>
      ) : loading ? (
        <div className="flex flex-1 items-center justify-center text-weak">{t("extensions.loadingPage")}</div>
      ) : (
        <iframe
          ref={iframeRef}
          title={page?.title ?? pageId}
          sandbox="allow-scripts"
          srcDoc={html}
          onLoad={sendContext}
          className="min-h-0 flex-1 w-full border-0 bg-bg"
        />
      )}
    </section>
  );
}
