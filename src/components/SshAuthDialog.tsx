import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { ipc } from "../lib/ipc";
import { useToastStore } from "../stores/toast";
import { useDialog } from "../lib/useDialog";
interface Challenge {
  id: number;
  sid: string;
  label: string;
  instructions: string;
  prompts: { text: string; echo: boolean }[];
}
function Answer({ challenge }: { challenge: Challenge }) {
  const [values, setValues] = useState<string[]>(challenge.prompts.map(() => ""));
  const [busy, setBusy] = useState(false),
    [error, setError] = useState("");
  const send = async (answers: string[] | null) => {
    setBusy(true);
    setError("");
    try {
      await ipc.sshAuthRespond(challenge.sid, challenge.id, answers);
      setValues(challenge.prompts.map(() => ""));
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  };
  const ref = useDialog(() => void send(null), busy);
  return (
    <div
      ref={ref}
      role="dialog"
      aria-modal="true"
      aria-label="SSH 交互认证"
      className="fixed inset-0 z-[70] flex items-center justify-center bg-black/70"
    >
      <form
        className="w-[440px] max-w-[95vw] max-h-[90vh] overflow-auto rounded-xl border border-edge bg-panel p-5 text-sm"
        onSubmit={(e) => {
          e.preventDefault();
          if (!busy) void send(values);
        }}
      >
        <h2 className="mb-2 text-base font-semibold">SSH 交互认证</h2>
        <p className="mb-3 break-all font-mono text-xs text-weak">{challenge.label}</p>
        <p className="mb-3 whitespace-pre-wrap select-text">{challenge.instructions}</p>
        {challenge.prompts.map((prompt, i) => (
          <label key={i} className="mb-3 block">
            {prompt.text || `认证信息 ${i + 1}`}
            <input
              autoFocus={i === 0}
              autoComplete="off"
              type={prompt.echo ? "text" : "password"}
              value={values[i]}
              disabled={busy}
              onChange={(e) => setValues((v) => v.map((x, j) => (i === j ? e.target.value : x)))}
              className="mt-1 w-full rounded-md border border-edge bg-raised px-2.5 py-1.5"
            />
          </label>
        ))}
        {error && (
          <p role="alert" className="text-danger">
            {error}
          </p>
        )}
        <div className="mt-4 flex justify-end gap-2">
          <button
            type="button"
            disabled={busy}
            onClick={() => void send(null)}
            className="rounded border border-edge px-3 py-1.5"
          >
            取消连接
          </button>
          <button disabled={busy} className="rounded bg-accent px-3 py-1.5 text-bg">
            {busy ? "正在认证…" : "提交"}
          </button>
        </div>
      </form>
    </div>
  );
}
export function SshAuthDialog() {
  const [queue, setQueue] = useState<Challenge[]>([]);
  useEffect(() => {
    let disposed = false;
    const off: (() => void)[] = [];
    const add = (promise: Promise<() => void>) => {
      void promise
        .then((un) => {
          if (disposed) un();
          else off.push(un);
        })
        .catch((e) => {
          if (!disposed) useToastStore.getState().push("error", `交互认证监听失败：${String(e)}`);
        });
    };
    add(
      listen<Challenge>("ssh-auth", (e) =>
        setQueue((q) => [...q.filter((v) => v.id !== e.payload.id), e.payload]),
      ),
    );
    add(listen<number>("ssh-auth-closed", (e) => setQueue((q) => q.filter((v) => v.id !== e.payload))));
    return () => {
      disposed = true;
      off.forEach((un) => un());
    };
  }, []);
  return queue[0] ? <Answer key={queue[0].id} challenge={queue[0]} /> : null;
}
