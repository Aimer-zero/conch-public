import { useState } from "react";
import { ClipboardCopy } from "lucide-react";
import { useToastStore } from "../../stores/toast";

export function KubernetesReviewLink({
  kind,
  label,
  disabled,
  reference,
}: {
  kind: "rollout-review" | "log-comparison";
  label: string;
  disabled: boolean;
  reference: () => Promise<object>;
}) {
  const [link, setLink] = useState("");
  const [busy, setBusy] = useState(false);
  async function share() {
    setBusy(true);
    try {
      const bytes = new TextEncoder().encode(JSON.stringify(await reference()));
      if (bytes.length > 4096) throw new Error("复查链接内容过长。");
      const payload = btoa(String.fromCharCode(...bytes))
        .replace(/\+/g, "-")
        .replace(/\//g, "_")
        .replace(/=+$/, "");
      setLink(`conch://${kind}/${payload}`);
    } catch (reason) {
      useToastStore.getState().push("error", String(reason));
    } finally {
      setBusy(false);
    }
  }
  return link ? (
    <div className="flex min-w-52 items-center gap-2">
      <input
        type="text"
        aria-label={label}
        className="min-w-0 flex-1 rounded border border-edge bg-panel px-2 py-1 font-mono"
        value={link}
        readOnly
      />
      <button
        type="button"
        className="toolbar-button"
        onClick={() =>
          void navigator.clipboard.writeText(link).then(
            () => useToastStore.getState().push("success", `已复制${label}。`),
            (reason) => useToastStore.getState().push("error", `复制失败，请从输入框复制。${String(reason)}`),
          )
        }
      >
        <ClipboardCopy size={14} aria-hidden="true" />
        复制链接
      </button>
    </div>
  ) : (
    <button
      type="button"
      className="toolbar-button shrink-0"
      disabled={busy || disabled}
      onClick={() => void share()}
    >
      <ClipboardCopy size={14} aria-hidden="true" />
      {busy ? "正在核对集群…" : `生成${label}`}
    </button>
  );
}
