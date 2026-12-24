import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { ArrowLeft, KeyRound } from "lucide-react";
import { ipc } from "../../lib/ipc";

const input = "w-full rounded border border-edge bg-raised px-2 py-1.5";
const profileName = /^[a-z0-9][a-z0-9_.-]{0,127}$/i;

export function KubernetesEksAccessSetup({
  profiles,
  onClose,
  onConfigured,
  onBusy,
}: {
  profiles: string[];
  onClose: () => void;
  onConfigured: (profile: string, region: string, account: string) => void;
  onBusy: (busy: boolean) => void;
}) {
  const id = useId();
  const [name, setName] = useState("");
  const [region, setRegion] = useState("us-east-1");
  const [access, setAccess] = useState("");
  const [secret, setSecret] = useState("");
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const mounted = useRef(false);
  const profile = name.trim();
  const duplicate = profiles.includes(profile);
  const canSave =
    profileName.test(profile) &&
    profile !== "default" &&
    !duplicate &&
    /^[a-z][a-z0-9-]*$/.test(region.trim()) &&
    !!access.trim() &&
    !!secret.trim();

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!canSave || busy) return;
    setBusy(true);
    onBusy(true);
    setError("");
    try {
      const startRegion = region.trim();
      const account = await ipc.kubeEksCreateAccessKey({
        profile,
        region: startRegion,
        accessKeyId: access.trim(),
        secretAccessKey: secret.trim(),
        ...(token.trim() ? { sessionToken: token.trim() } : {}),
      });
      if (mounted.current) onConfigured(profile, startRegion, account);
    } catch (reason) {
      if (mounted.current) setError(String(reason));
    } finally {
      if (mounted.current) setBusy(false);
      onBusy(false);
    }
  }

  return (
    <section
      aria-label="新建 AWS 访问密钥 Profile"
      className="mx-auto w-full max-w-3xl space-y-3 px-5 py-8 text-xs sm:px-8"
    >
      <button type="button" className="toolbar-button -ml-2 mb-1" disabled={busy} onClick={onClose}>
        <ArrowLeft size={14} aria-hidden="true" />
        返回 AWS EKS
      </button>
      <h3 className="flex items-center gap-2 text-lg font-semibold">
        <KeyRound size={19} className="text-accent" aria-hidden="true" />
        新建 AWS 访问密钥 Profile
      </h3>
      <form className="max-w-xl space-y-3" autoComplete="off" onSubmit={(event) => void save(event)}>
        <div className="grid gap-3 sm:grid-cols-2">
          <label htmlFor={id + "-profile"} className="space-y-1.5 text-weak">
            <span className="block">Profile 名称</span>
            <input
              id={id + "-profile"}
              className={input}
              value={name}
              onChange={(event) => setName(event.target.value)}
              placeholder="例如 cluster-readonly"
              spellCheck={false}
              aria-invalid={!!profile && (duplicate || !profileName.test(profile))}
              autoFocus
              disabled={busy}
            />
          </label>
          <label htmlFor={id + "-region"} className="space-y-1.5 text-weak">
            <span className="block">验证及发现区域</span>
            <input
              id={id + "-region"}
              className={input}
              value={region}
              onChange={(event) => setRegion(event.target.value)}
              placeholder="例如 us-east-1"
              spellCheck={false}
              disabled={busy}
            />
          </label>
        </div>
        {duplicate && (
          <p role="status" className="text-warn">
            此 Profile 已存在。请输入一个新名称。
          </p>
        )}
        <div className="grid gap-3 sm:grid-cols-2">
          <label htmlFor={id + "-access"} className="space-y-1.5 text-weak">
            <span className="block">Access Key ID</span>
            <input
              id={id + "-access"}
              className={input}
              value={access}
              onChange={(event) => setAccess(event.target.value)}
              spellCheck={false}
              disabled={busy}
            />
          </label>
          <label htmlFor={id + "-secret"} className="space-y-1.5 text-weak">
            <span className="block">Secret Access Key</span>
            <input
              id={id + "-secret"}
              type="password"
              className={input}
              value={secret}
              onChange={(event) => setSecret(event.target.value)}
              autoComplete="new-password"
              disabled={busy}
            />
          </label>
        </div>
        <label htmlFor={id + "-token"} className="block space-y-1.5 text-weak">
          <span className="block">Session Token（临时密钥需要）</span>
          <input
            id={id + "-token"}
            type="password"
            className={input}
            value={token}
            onChange={(event) => setToken(event.target.value)}
            autoComplete="new-password"
            disabled={busy}
          />
        </label>
        <p className="text-weak">通过 AWS 校验后，写入本机 AWS CLI 的 credentials 文件。</p>
        <button
          type="submit"
          className="toolbar-button border border-edge bg-raised"
          disabled={!canSave || busy}
        >
          {busy ? "正在验证…" : "验证并保存 Profile"}
        </button>
        {error && (
          <p role="alert" className="break-words text-danger">
            {error}
          </p>
        )}
      </form>
    </section>
  );
}
