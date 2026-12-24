import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  ArrowUpRight,
  Bell,
  CheckCheck,
  CheckCircle2,
  Info,
  Trash2,
  X,
  XCircle,
} from "lucide-react";
import { useI18n } from "../lib/i18n";
import { dispatchConchDeepLink, parseConchDeepLink } from "../lib/deepLinks";
import { workspaceToolsIpc, type NotificationItem } from "../lib/workspaceToolsIpc";

function kindIcon(kind: NotificationItem["kind"]) {
  switch (kind) {
    case "success":
      return <CheckCircle2 size={13} className="mt-0.5 shrink-0 text-ok" />;
    case "warning":
      return <AlertTriangle size={13} className="mt-0.5 shrink-0 text-warn" />;
    case "error":
      return <XCircle size={13} className="mt-0.5 shrink-0 text-danger" />;
    default:
      return <Info size={13} className="mt-0.5 shrink-0 text-neutral-400" />;
  }
}

export function NotificationCenterPopover({
  popoverDirection = "down",
}: {
  popoverDirection?: "up" | "down";
} = {}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [items, setItems] = useState<NotificationItem[]>([]);
  const ref = useRef<HTMLDivElement>(null);

  const load = useCallback(async () => {
    try {
      const list = await workspaceToolsIpc.notificationsList();
      if (Array.isArray(list)) setItems(list);
    } catch {
      // Outside Tauri runtime
    }
  }, []);

  useEffect(() => {
    void load();
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void Promise.resolve()
      .then(() =>
        listen<NotificationItem[]>("conch-notifications-updated", (ev) => {
          if (Array.isArray(ev.payload)) setItems(ev.payload);
        }),
      )
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [load]);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [open]);

  const unread = items.filter((n) => !n.read).length;

  const handleAction = (link: string) => {
    const parsed = parseConchDeepLink(link);
    if (parsed) {
      dispatchConchDeepLink(parsed);
      setOpen(false);
    }
  };

  return (
    <div ref={ref} className="relative inline-flex">
      <button
        type="button"
        onClick={() => {
          setOpen((v) => !v);
          if (!open && unread > 0) void workspaceToolsIpc.notificationsMarkAllRead().catch(() => {});
        }}
        title={t("notifications.title")}
        aria-label={t("notifications.title")}
        className={
          popoverDirection === "up"
            ? "statusbar-action relative"
            : "relative inline-flex h-6 w-6 items-center justify-center rounded border border-edge bg-panel text-neutral-300 transition-colors hover:border-neutral-600 hover:bg-raised hover:text-neutral-100"
        }
      >
        <Bell size={11} />
        {unread > 0 && (
          <span className="inline-flex h-3.5 min-w-3.5 items-center justify-center rounded-full bg-danger px-1 text-[9px] font-semibold text-white">
            {unread > 9 ? "9+" : unread}
          </span>
        )}
      </button>

      {open && (
        <div
          className={`absolute right-0 z-50 w-80 overflow-hidden rounded-xl border border-edge bg-panel shadow-2xl ${
            popoverDirection === "up" ? "bottom-full mb-1.5" : "top-full mt-1.5"
          }`}
        >
          <div className="flex items-center justify-between border-b border-edge px-3 py-2">
            <span className="text-xs font-semibold text-neutral-100">
              {t("notifications.title")} ({items.length})
            </span>
            <div className="flex items-center gap-1">
              <button
                type="button"
                onClick={() => void workspaceToolsIpc.notificationsMarkAllRead().catch(() => {})}
                title={t("notifications.markAllRead")}
                className="rounded p-1 text-weak hover:bg-raised hover:text-neutral-200"
              >
                <CheckCheck size={13} />
              </button>
              <button
                type="button"
                onClick={() => void workspaceToolsIpc.notificationsClear().catch(() => {})}
                title={t("notifications.clearAll")}
                className="rounded p-1 text-weak hover:bg-raised hover:text-danger"
              >
                <Trash2 size={13} />
              </button>
            </div>
          </div>

          <div className="max-h-80 divide-y divide-edge overflow-y-auto">
            {items.length === 0 ? (
              <div className="px-4 py-8 text-center text-xs text-weak">{t("notifications.empty")}</div>
            ) : (
              items.map((item) => (
                <div key={item.id} className="flex items-start gap-2.5 p-3 hover:bg-bg/60">
                  {kindIcon(item.kind)}
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center justify-between gap-2">
                      <span className="truncate text-xs font-medium text-neutral-100">{item.title}</span>
                      <button
                        type="button"
                        onClick={() => void workspaceToolsIpc.notificationsDismiss(item.id).catch(() => {})}
                        className="rounded p-0.5 text-weak hover:text-neutral-200"
                        aria-label={t("notifications.dismiss")}
                      >
                        <X size={11} />
                      </button>
                    </div>
                    {item.message && (
                      <p className="mt-0.5 line-clamp-3 text-[11px] text-weak">{item.message}</p>
                    )}
                    <div className="mt-1 flex items-center justify-between gap-2">
                      <span className="font-mono text-[10px] text-neutral-500">
                        {new Date(item.createdAt).toLocaleTimeString()}
                      </span>
                      {item.actionLink && (
                        <button
                          type="button"
                          onClick={() => handleAction(item.actionLink!)}
                          className="inline-flex items-center gap-0.5 text-[11px] text-accent hover:underline"
                        >
                          {item.actionLabel || t("notifications.openTarget")}
                          <ArrowUpRight size={11} />
                        </button>
                      )}
                    </div>
                  </div>
                </div>
              ))
            )}
          </div>
        </div>
      )}
    </div>
  );
}
