import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { ShieldAlert, X } from "lucide-react";
import { useI18n } from "../lib/i18n";
import { CONCH_DEEP_LINK_EVENT, dispatchConchDeepLink, type ConchDeepLinkTarget } from "../lib/deepLinks";
import { workspaceToolsIpc } from "../lib/workspaceToolsIpc";

interface Props {
  onOpenKubernetes: () => void;
  onOpenScheduler?: (jobId?: string) => void;
  onOpenDatabase?: () => void;
  onOpenInfra?: () => void;
  onOpenAutopilot?: (title?: string) => void;
}

/**
 * Listens for universal `conch://app/resource?...` & `conch://app/view?...` events from:
 * 1. Rust `~/.conch/cli.sock` (Ask AI Functions & `conch open-url` / `conch clusters show`)
 * 2. In-app AI chat clickable resource links, Scheduler alerts & Notification Center links
 *
 * Also shows a non-intrusive Safe Mode banner when Conch was launched with `--safe-mode`.
 */
export function ConchDeepLinkListener({
  onOpenKubernetes,
  onOpenScheduler,
  onOpenDatabase,
  onOpenInfra,
  onOpenAutopilot,
}: Props) {
  const { t } = useI18n();
  const [safeMode, setSafeMode] = useState(false);
  const [dismissedSafeBanner, setDismissedSafeBanner] = useState(false);

  useEffect(() => {
    let active = true;
    void Promise.resolve()
      .then(() => workspaceToolsIpc.extensionsList())
      .then((ov) => {
        if (active && ov?.safeMode) setSafeMode(true);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, []);

  useEffect(() => {
    const routeTarget = (target: ConchDeepLinkTarget | undefined) => {
      if (!target) {
        onOpenKubernetes();
        return;
      }
      if (target.kind === "view") {
        const sec = (target.section ?? "").toLowerCase();
        if (sec === "scheduler" && onOpenScheduler) {
          onOpenScheduler(target.name);
          return;
        }
        if ((sec === "database" || sec === "sql") && onOpenDatabase) {
          onOpenDatabase();
          return;
        }
        if (sec === "infra" && onOpenInfra) {
          onOpenInfra();
          return;
        }
        if (sec === "autopilot" && onOpenAutopilot) {
          onOpenAutopilot(target.name);
          return;
        }
      }
      onOpenKubernetes();
    };

    let unlisten: (() => void) | undefined;
    void Promise.resolve()
      .then(() =>
        listen<ConchDeepLinkTarget>("conch-deep-link", (ev) => {
          if (!ev.payload) return;
          routeTarget(ev.payload);
          dispatchConchDeepLink(ev.payload);
        }),
      )
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});

    const onLocalDeepLink = (ev: Event) => {
      const detail = (ev as CustomEvent<ConchDeepLinkTarget>).detail;
      routeTarget(detail);
    };
    window.addEventListener(CONCH_DEEP_LINK_EVENT, onLocalDeepLink);
    return () => {
      unlisten?.();
      window.removeEventListener(CONCH_DEEP_LINK_EVENT, onLocalDeepLink);
    };
  }, [onOpenKubernetes, onOpenScheduler, onOpenDatabase, onOpenInfra, onOpenAutopilot]);

  if (!safeMode || dismissedSafeBanner) return null;

  return (
    <div
      role="status"
      className="fixed left-1/2 top-2 z-50 flex -translate-x-1/2 items-center gap-2 rounded-full border border-warn/40 bg-panel px-3.5 py-1 text-xs text-warn shadow-xl"
    >
      <ShieldAlert size={13} />
      <span>{t("extensions.safeModeBanner")}</span>
      <button
        type="button"
        onClick={() => setDismissedSafeBanner(true)}
        className="rounded p-0.5 text-weak hover:text-neutral-100"
        aria-label={t("common.close")}
      >
        <X size={12} />
      </button>
    </div>
  );
}
